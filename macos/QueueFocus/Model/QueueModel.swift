import Foundation
import Observation
import os

/// A completion that can still be taken back: offered for eight seconds, as
/// in GNOME, and only while nothing else in the queue has changed, which is
/// also when the engine would refuse it.
struct UndoOffer: Equatable {
    let id: UInt64
    let title: String
    /// The queue's revision right after the completion.
    let revision: UInt64
    let expires: Date
}

/// What completing the current task came to.
enum CurrentCompletion: Equatable {
    case done(QueueTask)
    /// Now held no task.
    case empty
    case pending(String)
    /// The engine refused, or could not save; the message says why.
    case failed(String)

    var task: QueueTask? {
        if case .done(let task) = self { task } else { nil }
    }
}

/// What adding a task came to.
enum AddResult: Equatable {
    case added
    /// A task for the shared Now, sent: the server decides it. The string
    /// is the command its settlement will name.
    case pending(String)
    /// There was no text to add.
    case empty
    /// Refused, or not saved; the message says why.
    case failed(String)
}

/// What a request came to, as the engine answered it. The engine's
/// `QfError.Pending` is not a failure, so it never gets this far as one.
enum RequestResult<Value> {
    case done(Value)
    /// A change to the shared Now, sent; the server decides it.
    case pending(String)
    /// Refused, or not saved; the message says why.
    case failed(String)

    /// The value of a request that was done.
    var value: Value? {
        if case .done(let value) = self { value } else { nil }
    }
}

/// What taking a completion back came to.
enum UndoResult: Equatable {
    case undone
    /// The queue changed since, so the engine no longer has it to give back.
    case stale
    case pending(String)
    case failed(String)
}

/// The app's one engine, and everything the views show of it.
///
/// Every request goes to the engine, then the model takes a fresh snapshot;
/// the views and the status item read only from here. All of it runs on the
/// main actor: the work is tiny, and it keeps the engine's calls in order.
@MainActor
@Observable
final class QueueModel {
    /// How long a completion can be taken back, as in GNOME.
    static let undoWindow: TimeInterval = 8
    /// The most problems kept for the popover; the log has every one.
    static let keptProblems = 20

    private(set) var snapshot: QueueSnapshot
    private(set) var settings: QueueSettings
    /// The time the views show. It moves with every tick.
    private(set) var now: Date
    private(set) var undoOffer: UndoOffer?
    /// Why the last request from a view failed, for the popover's message line.
    var actionError: String?
    /// The server's answers to the adds an add field waits for, by command,
    /// each kept until its field takes it or goes.
    private(set) var settledAdds: [String: CommandSettlement] = [:]
    private(set) var recoveryChanges: [SyncRecoveryChange]

    /// Whether Now and its timer can be changed: always, without sync.
    var focusAvailable: Bool {
        snapshot.sync?.focusAvailable ?? true
    }

    /// The line that says how sync stands; `nil` without sync.
    var syncMessage: String? {
        snapshot.sync?.summary
    }
    /// Changes saved without being made crash-safe, and internal errors,
    /// oldest first.
    private(set) var problems: [String] = []
    /// The settings cannot be written: shown until a write works again.
    private(set) var settingsProblem: String?

    /// Told after every change and every tick, for what SwiftUI does not
    /// draw: the status item.
    @ObservationIgnored var didChange: @MainActor () -> Void = {}
    /// Told when the reminder says to flash.
    @ObservationIgnored var presentFlash: @MainActor (FlashEvent) -> Void = { _ in }
    /// Told of every problem the engine reports, after the message line is.
    @ObservationIgnored var didReport: @MainActor ([String]) -> Void = { _ in }

    @ObservationIgnored private var inbox = SettlementInbox()
    @ObservationIgnored private let engine: QueueEngine
    @ObservationIgnored private let clock: () -> Date
    @ObservationIgnored private let calendar: Calendar
    @ObservationIgnored private let log = Logger(subsystem: "org.queuefocus.QueueFocus", category: "engine")

    init(engine: QueueEngine, clock: @escaping () -> Date = Date.init, calendar: Calendar = .current) {
        self.engine = engine
        self.clock = clock
        self.calendar = calendar
        snapshot = engine.snapshot()
        settings = engine.settings()
        now = clock()
        recoveryChanges = engine.syncRecovery()
        // A receipt kept from before the app started was told then.
        if let settlement = snapshot.sync?.lastFocusSettlement { inbox.alreadyTold(settlement) }
        engine.listenForSyncReplies(listener: SyncReplies { [weak self] in self?.showSyncReply() })
    }

    // MARK: Reading

    func dismissRecovery(_ command: String) {
        perform { try engine.dismissSyncRecovery(command: command) }
    }

    func retrySync() {
        perform { try engine.retrySync() }
    }

    func exportSync(to destination: URL) -> Bool {
        perform { try engine.exportSync(destination: destination.path) }.value != nil
    }

    /// Unix seconds, as the engine counts them.
    var unixNow: UInt64 {
        UInt64(max(0, now.timeIntervalSince1970))
    }

    /// Seconds on a task's clock now; `nil` for a task that is not current.
    func elapsed(of task: QueueTask) -> UInt64? {
        elapsedSecs(task: task, now: unixNow)
    }

    /// The offer, while it can still be taken.
    var liveUndoOffer: UndoOffer? {
        if let sync = snapshot.sync {
            guard let undo = sync.undo else { return nil }
            return UndoOffer(id: undo.task, title: undo.title, revision: snapshot.revision,
                             expires: now.addingTimeInterval(TimeInterval(undo.remaining)))
        }
        guard let offer = undoOffer, now < offer.expires, snapshot.revision == offer.revision else {
            return nil
        }
        return offer
    }

    func flashStatus() -> FlashStatus? {
        try? engine.flashStatus(now: unixNow, localTime: localTime(now))
    }

    // MARK: The queue

    /// Add a task from an add field: where the engine puts a task with no
    /// bucket (Settings' choice, or, without sync, Now while it is empty), or
    /// as the current task. Blank text adds nothing.
    @discardableResult
    func add(_ text: String, asCurrent: Bool = false) -> AddResult {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return .empty }
        switch perform({ try engine.add(text: text, bucket: asCurrent ? .now : nil) }) {
        case .done: return .added
        case .pending(let command): return .pending(command)
        case .failed(let message): return .failed(message)
        }
    }

    /// Keep the server's answer to a pending add for `draft`, until it takes
    /// it or goes. An answer already in hand is kept at once.
    func awaitSettlement(of command: String, by draft: AddDraft) {
        inbox.wait(for: command, by: draft, latest: snapshot.sync?.lastFocusSettlement)
        publishSettledAdds()
    }

    /// The server's answer to an awaited add, once it has come. Taking it
    /// ends the wait.
    func takeSettlement(of command: String) -> CommandSettlement? {
        let settlement = inbox.take(command)
        publishSettledAdds()
        return settlement
    }

    /// Complete the current task, pulling the head of Next into Now. A task
    /// completed is the caller's to offer to undo.
    func completeCurrent() -> CurrentCompletion {
        switch perform({ try engine.completeCurrent() }) {
        case .done(let task): task.map(CurrentCompletion.done) ?? .empty
        case .pending(let command): .pending(command)
        case .failed(let message): .failed(message)
        }
    }

    /// Mark a listed task done. Returns whether it was; a completion sent to
    /// the sync server is not done yet.
    @discardableResult
    func complete(_ task: QueueTask) -> Bool {
        perform { try engine.complete(id: task.id) }.value != nil
    }

    /// Offer to undo the completion of `task`, which has just been made. Only
    /// the latest completion can be undone, so this replaces any other offer.
    func offerUndo(for task: QueueTask) {
        offerUndo(id: task.id, title: task.title)
    }

    /// Offer to undo the completion of task `id` again, for another eight
    /// seconds: the engine still has it, though the first offer ran out.
    func offerUndo(id: UInt64, title: String) {
        guard snapshot.sync == nil else { return }
        now = clock()
        undoOffer = UndoOffer(
            id: id,
            title: title,
            revision: snapshot.revision,
            expires: now.addingTimeInterval(Self.undoWindow)
        )
    }

    /// Take back the completion on offer, and say so on the message line if
    /// the queue has changed since.
    func undo() {
        guard let offer = snapshot.sync == nil ? undoOffer : liveUndoOffer else { return }
        if undo(id: offer.id) == .stale {
            actionError = "Nothing to undo: the queue changed since."
        }
    }

    /// Take back the completion of task `id`, on offer here or not: a
    /// notification can offer it for longer. An offer for it goes once it
    /// is undone or cannot be; it stays when the undo could not be saved, so
    /// it can be tried again, and the engine keeps its record for the same
    /// reason.
    @discardableResult
    func undo(id: UInt64) -> UndoResult {
        switch perform({ try engine.undoComplete(id: id) }) {
        case .done(let undone):
            if undoOffer?.id == id {
                undoOffer = nil
            }
            return undone ? .undone : .stale
        case .pending(let command):
            return .pending(command)
        case .failed(let message):
            return .failed(message)
        }
    }

    func togglePause() {
        perform { try engine.togglePause() }
    }

    func promote(_ task: QueueTask) {
        perform { try engine.promote(id: task.id) }
    }

    func promote(id: UInt64) {
        perform { try engine.promote(id: id) }
    }

    /// Move a task to the end of `bucket`; into Now, it becomes current.
    func move(id: UInt64, to bucket: Bucket) {
        perform { try engine.moveTask(id: id, bucket: bucket, index: nil) }
    }

    /// Drop a task in front of the row `before` in `bucket`, or at its end.
    /// `false` when that row has gone since it was drawn.
    @discardableResult
    func move(id: UInt64, to bucket: Bucket, before: UInt64?) -> Bool {
        perform { try engine.moveBefore(id: id, bucket: bucket, before: before) }.value ?? false
    }

    /// Move a task up (negative) or down within its bucket.
    func shift(id: UInt64, by delta: Int32) {
        perform { try engine.shift(id: id, delta: delta) }
    }

    func cycleTag(id: UInt64) {
        perform { try engine.cycleTag(id: id) }
    }

    func setTag(id: UInt64, _ tag: TaskTag?) {
        perform { try engine.setTag(id: id, tag: tag) }
    }

    /// Rename a task. A blank title is not a rename: nothing is asked of the
    /// engine and the old title stays.
    @discardableResult
    func rename(id: UInt64, to title: String) -> Bool {
        guard !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        return perform { try engine.rename(id: id, title: title) }.value != nil
    }

    /// Delete a task for good; unlike a completion, it cannot be undone.
    func remove(id: UInt64) {
        perform { try engine.remove(id: id) }
    }

    /// Mark a task done from a window: the current task as by Done, any other
    /// deleted. Either way the popover offers to undo it, which the GNOME
    /// windows do not.
    func complete(id: UInt64) {
        guard let task = task(id) else { return }
        if complete(task) {
            offerUndo(for: task)
        }
    }

    /// The task with this id, wherever it is.
    func task(_ id: UInt64) -> QueueTask? {
        if snapshot.current?.id == id { return snapshot.current }
        return (snapshot.side + snapshot.next + snapshot.later).first { $0.id == id }
    }

    // MARK: Settings

    func setSettings(_ settings: QueueSettings) {
        perform { try engine.setSettings(settings: settings) }
    }

    // MARK: The reminder

    /// Flash now, whatever the quiet rules say, so long as Now holds a task.
    /// The wait for the next one starts over. Returns whether there was one.
    @discardableResult
    func flashNow() -> Bool {
        now = clock()
        guard let flash = engine.flashNow(now: unixNow, random: .random(in: 0..<30)) else { return false }
        presentFlash(flash)
        refresh()
        return true
    }

    // MARK: The clock

    /// One second of the app: the engine writes changed settings and says
    /// whether to flash, and the views' clocks move on.
    func tick() {
        now = clock()
        do {
            let tick = try engine.tick(now: unixNow, localTime: localTime(now), random: .random(in: 0..<30))
            if tick.settingsOutageEnded {
                settingsProblem = nil
            }
            if let problem = tick.settingsProblem {
                settingsProblem = problem
                tell([problem])
            }
            hear(tick.settlements)
            report(tick.problems)
            if let flash = tick.flash {
                presentFlash(flash)
            }
        } catch {
            log.error("tick failed: \(Self.describe(error), privacy: .public)")
        }
        refresh()
    }

    /// The sync server has answered: show what it said at once, not a tick
    /// later. A change to Now is confirmed when the server confirms it, and
    /// edits made offline go out one after the other.
    private func showSyncReply() {
        now = clock()
        refresh()
    }

    /// The user has come to look: do not sit out a wait begun in an outage.
    func askServerSoon() {
        engine.askServerSoon()
    }

    /// Write anything not yet written. Called as the app quits; returns the
    /// problems there is no longer time to show.
    func flush() -> [String] {
        engine.flush()
    }

    /// Why the settings are not in their file, so quitting now would lose
    /// changes: what the last failed write said. Nil once they are saved.
    var settingsUnsavedProblem: String? {
        engine.settingsUnsavedProblem()
    }

    /// Show the settings problem again: the user stayed rather than quit,
    /// and the quit's write took the outage's one telling.
    func showSettingsProblem(_ problem: String) {
        settingsProblem = problem
    }

    /// Show a problem the engine reported, and log it.
    func report(_ problems: [String]) {
        guard !problems.isEmpty else { return }
        self.problems = Array((self.problems + problems).suffix(Self.keptProblems))
        tell(problems)
    }

    /// Log problems, and pass them on to be notified.
    private func tell(_ problems: [String]) {
        for problem in problems {
            log.error("\(problem, privacy: .public)")
        }
        didReport(problems)
    }

    /// Put away the problem the message line shows, the latest; the one
    /// before it, if any, shows next. Two can come in one tick, as a refused
    /// credential and the warning from saving what that stopped.
    func dismissProblem() {
        _ = problems.popLast()
    }

    /// Put the settings problem away; it does not come back for this outage.
    func dismissSettingsProblem() {
        settingsProblem = nil
    }

    // MARK: Plumbing

    /// Run a request; on failure say why on the message line. Either way the
    /// snapshot is fresh afterwards, since a failure can follow a change. A
    /// refusal of something else can come with it: the line then says why
    /// this failed, as the user has only just asked for it, and the refusal
    /// stays listed in Settings.
    @discardableResult
    private func perform<T>(_ request: () throws -> T) -> RequestResult<T> {
        let result: RequestResult<T>
        do {
            result = .done(try request())
        } catch QfError.Pending(let command, _) {
            result = .pending(command)
        } catch {
            result = .failed(Self.describe(error))
        }
        actionError = nil
        refresh()
        if case .failed(let message) = result { actionError = message }
        return result
    }

    /// Take in what the sync server has answered, then show everything
    /// afresh. In that order: the status keeps the last receipt to Now, and
    /// read before the events that led up to it, it would be told ahead of
    /// them, and again in its own turn after many.
    private func refresh() {
        if self.snapshot.sync != nil { hear(engine.takeSyncReply()) }
        let snapshot = engine.snapshot()
        if snapshot != self.snapshot { self.snapshot = snapshot }
        let recovery = engine.syncRecovery()
        if recovery != recoveryChanges { recoveryChanges = recovery }
        // The settlement event can be missed; the status keeps the last one.
        if let settlement = snapshot.sync?.lastFocusSettlement, inbox.hearInStatus(settlement) {
            told(settlement)
        }
        if inbox.hasAbandoned {
            inbox.dropAbandoned()
            publishSettledAdds()
        }
        let settings = engine.settings()
        if settings != self.settings { self.settings = settings }
        didChange()
    }

    /// Receipts that came as events: tell those not heard already.
    private func hear(_ settlements: [CommandSettlement]) {
        for settlement in settlements where inbox.hear(settlement) { told(settlement) }
    }

    /// A receipt from the server, heard for the first time, by either way it
    /// came. A refusal is said on the message line.
    private func told(_ settlement: CommandSettlement) {
        if !settlement.applied {
            actionError = settlement.message ?? "The shared change was not applied."
        }
        publishSettledAdds()
    }

    /// Show the add fields the receipts held for them, when that changed.
    private func publishSettledAdds() {
        if inbox.held != settledAdds { settledAdds = inbox.held }
    }

    private func localTime(_ date: Date) -> TimeOfDay {
        let parts = calendar.dateComponents([.hour, .minute], from: date)
        return TimeOfDay(hour: UInt8(parts.hour ?? 12), minute: UInt8(parts.minute ?? 0))
    }

    static func describe(_ error: Error) -> String {
        switch error {
        case QfError.Pending(_, let message), QfError.Persistence(let message),
             QfError.InvalidArgument(let message):
            message
        default:
            String(describing: error)
        }
    }
}

extension QueueModel: DraftHost {}
