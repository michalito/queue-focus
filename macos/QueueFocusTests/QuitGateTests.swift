import Foundation
import Testing
@testable import QueueFocus

/// A model over an engine of its own whose settings were changed, with the
/// settings file blocked or not.
@MainActor
private final class Quitting {
    let dir: URL
    let model: QueueModel
    var asked: [String] = []
    var logged: [String] = []

    init(blocked: Bool) throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("qf-quit-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        model = QueueModel(engine: try QueueEngine(dir: dir.path))
        if blocked {
            // A directory where the file belongs: every write fails.
            try FileManager.default.createDirectory(at: blocker, withIntermediateDirectories: true)
        }
        var settings = model.settings
        settings.showTimer.toggle()
        model.setSettings(settings)
    }

    var blocker: URL { dir.appendingPathComponent("settings.json") }

    func gate(answering answer: @escaping (Quitting) -> QuitGate.Choice) -> QuitGate {
        QuitGate(
            flush: { [model] in model.flush() },
            unsavedProblem: { [model] in model.settingsUnsavedProblem },
            ask: { [unowned self] problem in
                asked.append(problem)
                return answer(self)
            },
            log: { [unowned self] in logged.append($0) }
        )
    }

    deinit {
        try? FileManager.default.removeItem(at: dir)
    }
}

@MainActor
@Suite struct QuitGateTests {
    @Test func savedSettingsQuitWithoutAsking() throws {
        let q = try Quitting(blocked: false)
        #expect(q.gate { _ in .stay }.decide(.user) == .quit)
        #expect(q.asked.isEmpty)
        #expect(q.logged.isEmpty)
        #expect(FileManager.default.fileExists(atPath: q.blocker.path), "written on the way out")
    }

    /// The user who stays sees why the settings are unsaved again: the
    /// quit's write took the outage's one telling.
    @Test func aUserWithUnsavedSettingsIsAskedAndCanStay() throws {
        let q = try Quitting(blocked: true)
        let outcome = q.gate { _ in .stay }.decide(.user)
        let problem = try #require(q.asked.first)
        #expect(problem.contains("could not save"), "\(problem)")
        #expect(outcome == .stay(problem: problem, others: []))
        #expect(q.asked.count == 1)
        #expect(q.logged.isEmpty, "nothing is lost yet")
    }

    @Test func tryingAgainQuitsOnceTheWriteWorks() throws {
        let q = try Quitting(blocked: true)
        let outcome = q.gate { q in
            try? FileManager.default.removeItem(at: q.blocker)
            return .tryAgain
        }.decide(.user)
        #expect(outcome == .quit)
        #expect(q.asked.count == 1)
        #expect(q.model.settingsUnsavedProblem == nil)
        #expect(!q.logged.contains(QuitGate.lost))
    }

    /// Trying again while the file still cannot be written asks again,
    /// with the same words, until the user answers otherwise.
    @Test func tryingAgainInVainAsksAgain() throws {
        let q = try Quitting(blocked: true)
        var answers: [QuitGate.Choice] = [.tryAgain, .tryAgain, .quitAnyway]
        #expect(q.gate { _ in answers.removeFirst() }.decide(.user) == .quit)
        #expect(q.asked.count == 3)
        #expect(Set(q.asked).count == 1)
        #expect(q.logged.contains(QuitGate.lost))
    }

    /// Quit Anyway writes once more before it goes: the file may have come
    /// right while the user was asked, or the answer came from a quit that
    /// could not wait, such as a signal. Nothing is lost then.
    @Test func quittingAnywayWritesOnceMore() throws {
        let q = try Quitting(blocked: true)
        let outcome = q.gate { q in
            try? FileManager.default.removeItem(at: q.blocker)
            return .quitAnyway
        }.decide(.user)
        #expect(outcome == .quit)
        #expect(q.model.settingsUnsavedProblem == nil)
        #expect(!q.logged.contains(QuitGate.lost), "nothing was lost")
    }

    /// The user who stays sees the settings' trouble on the settings line,
    /// and only the rest of what the quit told with the other problems,
    /// though each attempt put the settings' trouble in its own words.
    @Test func stayingKeepsEveryReasonOutOfTheOtherProblems() {
        var flushes = [["could not save: first", "the journal is not crash-safe"], []]
        var reasons = ["could not save: first", "could not save: second", "could not save: second"]
        var answers: [QuitGate.Choice] = [.tryAgain, .stay]
        let gate = QuitGate(
            flush: { flushes.removeFirst() },
            unsavedProblem: { reasons.removeFirst() },
            ask: { _ in answers.removeFirst() },
            log: { _ in Issue.record("nothing is logged for a quit that stays") }
        )
        #expect(gate.decide(.user) == .stay(problem: "could not save: second",
                                            others: ["the journal is not crash-safe"]))
    }

    @Test func quittingAnywayLeavesWhatIsLostInTheLog() throws {
        let q = try Quitting(blocked: true)
        #expect(q.gate { _ in .quitAnyway }.decide(.user) == .quit)
        #expect(q.logged.contains { $0.contains("could not save") })
        #expect(q.logged.last == QuitGate.lost)
    }

    /// Logging out, restarting, shutting down or a signal waits for nobody.
    @Test func theSystemAndASignalAreNeverAsked() throws {
        for cause in [QuitGate.Cause.system, .signal] {
            let q = try Quitting(blocked: true)
            #expect(q.gate { _ in .stay }.decide(cause) == .quit, "\(cause)")
            #expect(q.asked.isEmpty, "\(cause)")
            #expect(q.logged.last == QuitGate.lost, "\(cause)")
        }
    }

    /// A write that lands while the user is asked leaves nothing to show.
    @Test func stayingAfterAWriteLandedShowsNoProblem() throws {
        let q = try Quitting(blocked: true)
        let outcome = q.gate { q in
            try? FileManager.default.removeItem(at: q.blocker)
            _ = q.model.flush()
            return .stay
        }.decide(.user)
        #expect(outcome == .stay(problem: nil, others: []))
    }
}
