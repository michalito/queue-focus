import Foundation
import Testing
@testable import QueueFocus

/// A clock the test moves by hand. It starts at the real time, because the
/// engine times the first wait for a flash from the real clock.
private final class ManualClock: @unchecked Sendable {
    var date = Date()

    func advance(_ seconds: TimeInterval) {
        date = date.addingTimeInterval(seconds)
    }
}

/// A model over an engine in a directory of its own, removed afterwards.
@MainActor
private final class Fixture {
    let dir: URL
    let clock = ManualClock()
    let model: QueueModel
    var changes = 0
    var flashes: [FlashEvent] = []
    var reported: [[String]] = []
    var copies: [URL] = []

    init() throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("qf-model-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let engine = try QueueEngine(dir: dir.path)
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let clock = clock
        model = QueueModel(engine: engine, clock: { clock.date }, calendar: calendar)
        model.didChange = { [unowned self] in changes += 1 }
        model.presentFlash = { [unowned self] in flashes.append($0) }
        model.didReport = { [unowned self] in reported.append($0) }
    }

    /// Reopen the committed files in isolation while this live fixture keeps
    /// the original directory locked, just as a running app now does.
    func reopenedCopy() throws -> QueueModel {
        let copy = dir.appendingPathExtension(UUID().uuidString)
        try FileManager.default.createDirectory(at: copy, withIntermediateDirectories: true)
        copies.append(copy)
        for name in ["tasks.json", "settings.json"] {
            let source = dir.appendingPathComponent(name)
            if FileManager.default.fileExists(atPath: source.path) {
                try FileManager.default.copyItem(at: source, to: copy.appendingPathComponent(name))
            }
        }
        return QueueModel(engine: try QueueEngine(dir: copy.path), clock: { self.clock.date })
    }

    deinit {
        for copy in copies { try? FileManager.default.removeItem(at: copy) }
        try? FileManager.default.removeItem(at: dir)
    }
}

@MainActor
@Suite struct QueueModelTests {
    @Test func addingGoesWhereSettingsSayOrToNow() throws {
        let f = try Fixture()
        // Nothing is being done yet: the first task is the one to do.
        #expect(f.model.add("read the mail") == .added)
        #expect(f.model.snapshot.current?.title == "read the mail")
        #expect(f.model.add("write notes") == .added)
        #expect(f.model.snapshot.next.map(\.title) == ["write notes"])
        #expect(f.model.add("  ship it #w  ", asCurrent: true) == .added)
        #expect(f.model.snapshot.current?.title == "ship it")
        #expect(f.model.snapshot.current?.tag == .work)
        #expect(f.model.snapshot.next.map(\.title) == ["read the mail", "write notes"])
        #expect(f.changes >= 3)
    }

    @Test func completingTheCurrentTaskSaysWhatCameOfIt() throws {
        let f = try Fixture()
        #expect(f.model.completeCurrent() == .empty, "Now is empty")
        f.model.add("ship", asCurrent: true)
        let task = try #require(f.model.snapshot.current)
        #expect(f.model.completeCurrent() == .done(task))
        f.model.add("write", asCurrent: true)
        // A folder where the task file goes: the save cannot happen.
        let file = f.dir.appendingPathComponent("tasks.json")
        try FileManager.default.removeItem(at: file)
        try FileManager.default.createDirectory(at: file.appendingPathComponent("in-the-way"), withIntermediateDirectories: true)
        guard case .failed(let message) = f.model.completeCurrent() else {
            Issue.record("a failed save is not an empty Now")
            return
        }
        #expect(message.contains("could not save"))
        #expect(f.model.snapshot.current?.title == "write")
    }

    @Test func anUndoByIdSaysWhatCameOfIt() throws {
        let f = try Fixture()
        f.model.add("ship", asCurrent: true)
        let task = try #require(f.model.completeCurrent().task)
        f.model.offerUndo(for: task)
        f.model.add("other")
        #expect(f.model.undo(id: task.id) == .stale)
        #expect(f.model.undoOffer == nil, "an offer that cannot work goes")
        f.model.add("again", asCurrent: true)
        let again = try #require(f.model.completeCurrent().task)
        f.model.offerUndo(for: again)
        #expect(f.model.undo(id: again.id) == .undone)
        #expect(f.model.undoOffer == nil)
        #expect(f.model.snapshot.current?.title == "again")
    }

    /// Word of an answer comes on the engine's thread, and it is taken in
    /// here at once. This server is not there, which is an answer too, and
    /// asked again at once: the second answer only comes if the first was
    /// taken in, as that is what sends the second request.
    @Test func anAnswerFromTheSyncServerIsTakenInWithoutATick() async throws {
        let dir = try SyncDirectory()
        defer { dir.remove() }
        let model = QueueModel(engine: try QueueEngine(dir: dir.url.path))
        var changes = 0
        model.didChange = { changes += 1 }
        model.tick()
        let ticked = changes
        let deadline = ContinuousClock.now + .seconds(5)
        while changes < ticked + 2, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(changes >= ticked + 2)
    }

    /// A refusal from the server is told as it comes, with no tick.
    @Test func aRefusalIsToldAsItComes() async throws {
        let server = try RefusingSyncServer()
        let dir = try SyncDirectory(server: server.url)
        defer { dir.remove() }
        let model = QueueModel(engine: try QueueEngine(dir: dir.url.path))
        #expect(model.add("from here") == .added, "shown until the server says no")
        let deadline = ContinuousClock.now + .seconds(5)
        while model.actionError == nil, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(model.actionError == RefusingSyncServer.reason)
        #expect(model.recoveryChanges.count == 1)
        #expect(model.snapshot.next.isEmpty)
    }

    /// The refusal can come in with a request that fails for a reason of its
    /// own. Whoever made that request, a shortcut or a link too, hears that.
    @Test func aRequestThatFailsSaysItsOwnReasonThoughARefusalComesWithIt() throws {
        let server = try RefusingSyncServer(held: true)
        let dir = try SyncDirectory(server: server.url)
        defer { dir.remove() }
        let model = QueueModel(engine: try QueueEngine(dir: dir.url.path))
        #expect(model.add("from here") == .added)
        #expect(model.recoveryChanges.isEmpty)
        server.letGo()
        // Not a suspension from here on, so word of the answer cannot be
        // acted on first: one of these requests is what takes it in.
        let deadline = ContinuousClock.now + .seconds(5)
        while model.recoveryChanges.isEmpty, ContinuousClock.now < deadline {
            Thread.sleep(forTimeInterval: 0.02)
            #expect(model.add("#w @later") == .failed("empty title"))
            #expect(model.actionError == "empty title")
        }
        #expect(model.recoveryChanges.count == 1, "and the refusal is listed")
    }

    @Test func problemsReachTheMessageLineAndWhoeverListens() throws {
        let f = try Fixture()
        var heard: [[String]] = []
        f.model.didReport = { heard.append($0) }
        f.model.report(["could not save"])
        f.model.report([])
        #expect(f.model.problems == ["could not save"])
        #expect(heard == [["could not save"]], "once, and not for nothing")
    }

    @Test func dismissingAProblemShowsTheOneBeforeIt() throws {
        let f = try Fixture()
        f.model.report(["the credentials were refused", "the suspension is not crash-safe"])
        f.model.dismissProblem()
        #expect(f.model.problems == ["the credentials were refused"])
        f.model.dismissProblem()
        #expect(f.model.problems.isEmpty)
    }

    /// The engine stamps the timer with the real clock, so this follows how
    /// the time moves, not what it reads.
    @Test func pausingFreezesTheClockAndSurvivesAReopen() throws {
        let f = try Fixture()
        f.model.add("ship", asCurrent: true)
        // The engine stamped the task with the real time: start the test's
        // clock there, and let the model read it, so the first reading is
        // not cut short at zero.
        f.clock.date = Date()
        f.model.tick()
        let task = { try #require(f.model.snapshot.current) }
        let running = try #require(f.model.elapsed(of: try task()))
        f.clock.advance(120)
        f.model.tick()
        #expect(try f.model.elapsed(of: try task()) == running + 120, "it runs with the clock")
        f.model.togglePause()
        let paused = try #require(f.model.elapsed(of: try task()))
        f.clock.advance(600)
        f.model.tick()
        #expect(try f.model.elapsed(of: try task()) == paused, "and stops while paused")
        let reopened = try f.reopenedCopy()
        let stored = try #require(reopened.snapshot.current)
        #expect(stored.pausedAt == (try task()).pausedAt && stored.pausedAt != nil, "the pause is in the file")
        #expect(reopened.elapsed(of: stored) == paused)
        f.model.togglePause()
        let resumed = try #require(f.model.elapsed(of: try task()))
        f.clock.advance(60)
        f.model.tick()
        #expect(try f.model.elapsed(of: try task()) == resumed + 60, "and runs again once resumed")
    }

    @Test func everySettingSurvivesAReopen() throws {
        let f = try Fixture()
        var settings = f.model.settings
        settings.intervalMin = 25
        settings.vary.toggle()
        settings.intensity = .strong
        settings.color = .orange
        settings.quietPaused.toggle()
        settings.quietHours.toggle()
        settings.quietFrom = TimeOfDay(hour: 8, minute: 30)
        settings.quietTo = TimeOfDay(hour: 17, minute: 45)
        settings.theme = .dark
        settings.showTimer.toggle()
        settings.defaultBucket = .later
        f.model.setSettings(settings)
        #expect(f.model.settings == settings)
        // The engine writes settings on its next tick.
        f.model.tick()
        #expect(try f.reopenedCopy().settings == settings)
    }

    @Test func blankTextAddsNothingAndSaysNothing() throws {
        let f = try Fixture()
        #expect(f.model.add("   ") == .empty)
        #expect(f.model.actionError == nil)
        #expect(f.model.snapshot.revision == 0)
    }

    @Test func aRefusedAddSaysWhy() throws {
        let f = try Fixture()
        #expect(f.model.add("#w @later") == .failed("empty title"))
        #expect(f.model.actionError == "empty title")
        // The next request that works clears the message.
        #expect(f.model.add("real") == .added)
        #expect(f.model.actionError == nil)
    }

    @Test func aCompletionCanBeUndoneWhileNothingElseChanges() throws {
        let f = try Fixture()
        f.model.add("first", asCurrent: true)
        f.model.add("second")
        let done = try #require(f.model.completeCurrent().task)
        f.model.offerUndo(for: done)
        #expect(f.model.snapshot.current?.title == "second")
        #expect(f.model.liveUndoOffer?.title == "first")

        f.model.undo()
        #expect(f.model.snapshot.current?.title == "first")
        #expect(f.model.snapshot.next.map(\.title) == ["second"])
        #expect(f.model.liveUndoOffer == nil)
        #expect(f.model.actionError == nil)
    }

    @Test func completingASideTaskOffersToUndoItToo() throws {
        let f = try Fixture()
        f.model.add("beside @side")
        let side = try #require(f.model.snapshot.side.first)
        #expect(f.model.complete(side))
        f.model.offerUndo(for: side)
        #expect(f.model.snapshot.side.isEmpty)
        f.model.undo()
        #expect(f.model.snapshot.side.map(\.title) == ["beside"])
    }

    @Test func anyOtherChangeWithdrawsTheOffer() throws {
        let f = try Fixture()
        f.model.add("first", asCurrent: true)
        f.model.add("second")
        let done = try #require(f.model.completeCurrent().task)
        f.model.offerUndo(for: done)
        f.model.togglePause()
        #expect(f.model.liveUndoOffer == nil)

        // Asked anyway, the engine refuses and the model says why.
        f.model.undo()
        #expect(f.model.actionError == "Nothing to undo: the queue changed since.")
        #expect(f.model.snapshot.current?.title == "second")
    }

    /// An undo that could not be saved can be tried again once the trouble
    /// is gone: the offer stays, as the engine's record does.
    @Test func anUndoThatCannotBeSavedCanBeTriedAgain() throws {
        let f = try Fixture()
        f.model.add("first", asCurrent: true)
        f.model.offerUndo(for: try #require(f.model.completeCurrent().task))
        let tasks = f.dir.appendingPathComponent("tasks.json")
        let saved = f.dir.appendingPathComponent("tasks.json.saved")
        // A directory where the file belongs makes every save fail.
        try FileManager.default.moveItem(at: tasks, to: saved)
        try FileManager.default.createDirectory(at: tasks, withIntermediateDirectories: false)

        f.model.undo()
        #expect(f.model.actionError?.contains("could not save") == true)
        #expect(f.model.snapshot.current == nil, "nothing was restored")
        #expect(f.model.liveUndoOffer != nil, "the offer stays for another try")

        try FileManager.default.removeItem(at: tasks)
        try FileManager.default.moveItem(at: saved, to: tasks)
        f.model.undo()
        #expect(f.model.actionError == nil)
        #expect(f.model.snapshot.current?.title == "first")
        #expect(f.model.liveUndoOffer == nil)
    }

    @Test func theOfferLastsEightSeconds() throws {
        let f = try Fixture()
        f.model.add("first", asCurrent: true)
        f.model.offerUndo(for: try #require(f.model.completeCurrent().task))
        f.clock.advance(7.9)
        f.model.tick()
        #expect(f.model.liveUndoOffer != nil)
        f.clock.advance(0.1)
        f.model.tick()
        #expect(f.model.liveUndoOffer == nil)
    }

    @Test func theTickDeliversADueFlash() throws {
        let f = try Fixture()
        f.model.add("focus #p", asCurrent: true)
        var settings = f.model.settings
        settings.intervalMin = 1
        settings.vary = false
        f.model.setSettings(settings)
        f.model.tick()
        #expect(f.flashes.isEmpty)
        f.clock.advance(60)
        f.model.tick()
        let flash = try #require(f.flashes.first)
        #expect(flash.title == "focus")
        #expect(flash.style == .edges)
        #expect(flash.palette == .orange)
    }

    @Test func aSettingsWriteFailureIsReportedOnce() throws {
        let f = try Fixture()
        // A directory where the file belongs makes every write fail.
        try FileManager.default.createDirectory(at: f.dir.appendingPathComponent("settings.json"), withIntermediateDirectories: true)
        var settings = f.model.settings
        settings.showTimer = false
        f.model.setSettings(settings)
        #expect(!f.model.settings.showTimer, "the value in memory is the user's at once")
        for _ in 0..<5 {
            f.clock.advance(1)
            f.model.tick()
        }
        #expect(f.model.problems.isEmpty, "an outage is not kept with the one-off problems")
        #expect(f.model.settingsProblem?.contains("settings.json") == true)
        #expect(f.reported.count == 1, "and it is told once")
        f.model.dismissSettingsProblem()
        #expect(f.model.settingsProblem == nil)
    }

    /// The message line says the settings cannot be written only while that
    /// is so: once a write works, it goes.
    @Test func aSettingsProblemGoesWhenAWriteWorks() throws {
        let f = try Fixture()
        let blocker = f.dir.appendingPathComponent("settings.json")
        try FileManager.default.createDirectory(at: blocker, withIntermediateDirectories: true)
        var settings = f.model.settings
        settings.showTimer = false
        f.model.setSettings(settings)
        f.clock.advance(1)
        f.model.tick()
        #expect(f.model.settingsProblem != nil)
        try FileManager.default.removeItem(at: blocker)
        for _ in 0..<40 where f.model.settingsProblem != nil {
            f.clock.advance(1)
            f.model.tick()
        }
        #expect(f.model.settingsProblem == nil, "the retry wrote the file")
        #expect(FileManager.default.fileExists(atPath: blocker.path))
    }

    @Test func everyTickMovesTheClockAndRedraws() throws {
        let f = try Fixture()
        f.model.add("t", asCurrent: true)
        let before = f.changes
        let start = f.model.unixNow
        f.clock.advance(125)
        f.model.tick()
        #expect(f.model.unixNow == start + 125)
        #expect(f.changes == before + 1)
        let current = try #require(f.model.snapshot.current)
        #expect(f.model.elapsed(of: current) != nil)
    }

    @Test func theWindowsRequestsReachTheEngine() throws {
        let f = try Fixture()
        f.model.add("a @next")
        f.model.add("b @next")
        f.model.add("c @later")
        let ids = f.model.snapshot.next.map(\.id)
        let later = try #require(f.model.snapshot.later.first)

        #expect(f.model.move(id: later.id, to: .next, before: ids[0]))
        #expect(f.model.snapshot.next.map(\.title) == ["c", "a", "b"])
        #expect(!f.model.move(id: ids[0], to: .side, before: ids[1]), "b is not in Side")
        #expect(f.model.actionError == nil, "a stale row is no error")

        f.model.shift(id: later.id, by: 1)
        #expect(f.model.snapshot.next.map(\.title) == ["a", "c", "b"])
        f.model.cycleTag(id: later.id)
        #expect(f.model.task(later.id)?.tag == .work)
        f.model.setTag(id: later.id, .personal)
        #expect(f.model.task(later.id)?.tag == .personal)
        f.model.move(id: later.id, to: .side)
        #expect(f.model.snapshot.side.map(\.title) == ["c"])
        f.model.promote(id: later.id)
        #expect(f.model.snapshot.current?.title == "c")
        f.model.remove(id: ids[1])
        #expect(f.model.task(ids[1]) == nil)
    }

    @Test func aBlankRenameAsksNothingOfTheEngine() throws {
        let f = try Fixture()
        f.model.add("kept @next")
        let id = try #require(f.model.snapshot.next.first?.id)
        let revision = f.model.snapshot.revision
        #expect(!f.model.rename(id: id, to: "   "))
        #expect(f.model.actionError == nil)
        #expect(f.model.snapshot.revision == revision)
        #expect(f.model.rename(id: id, to: " renamed "))
        #expect(f.model.task(id)?.title == "renamed")
    }

    /// A completion from a window can be undone from the popover, which the
    /// GNOME windows do not offer.
    @Test func aWindowCompletionOffersUndo() throws {
        let f = try Fixture()
        f.model.add("first", asCurrent: true)
        let id = try #require(f.model.snapshot.current?.id)
        f.model.complete(id: id)
        #expect(f.model.snapshot.current == nil)
        #expect(f.model.liveUndoOffer?.id == id)
        f.model.complete(id: 999)
        #expect(f.model.liveUndoOffer?.id == id, "nothing to complete changes nothing")
    }

    @Test func flashNowGoesThroughTheSamePathAsAScheduledFlash() throws {
        let f = try Fixture()
        #expect(!f.model.flashNow(), "nothing in Now")
        #expect(f.flashes.isEmpty)
        f.model.add("focus", asCurrent: true)
        #expect(f.model.flashNow())
        #expect(f.flashes.map(\.title) == ["focus"])
        guard case .scheduled(let remaining)? = f.model.flashStatus() else {
            Issue.record("expected a scheduled flash")
            return
        }
        #expect(remaining == 15 * 60, "the wait started over")
    }

    @Test func theFlashStatusFollowsTheQueue() throws {
        let f = try Fixture()
        #expect(f.model.flashStatus() == .held(reason: .noCurrentTask))
        f.model.add("t", asCurrent: true)
        guard case .scheduled = f.model.flashStatus() else {
            Issue.record("expected a scheduled flash, got \(String(describing: f.model.flashStatus()))")
            return
        }
    }
}
