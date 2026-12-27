import ServiceManagement
import Testing
@testable import QueueFocus

/// Stands in for the system's login items, and counts what is read of them:
/// a copy of the app that reads the status takes the user's item for itself.
@MainActor
private final class FakeService: LoginItemService {
    var current: SMAppService.Status = .notRegistered
    var refuses = false
    private(set) var calls: [String] = []
    private(set) var reads = 0

    struct Refused: Error {}

    var status: SMAppService.Status {
        reads += 1
        return current
    }

    func register() throws {
        calls.append("register")
        if refuses { throw Refused() }
        current = .enabled
    }

    func unregister() throws {
        calls.append("unregister")
        if refuses { throw Refused() }
        current = .notRegistered
    }
}

@MainActor
@Suite struct LoginItemTests {
    @Test func turningItOnAndOffFollowsTheSystem() {
        let service = FakeService()
        let item = LoginItem(service: service)
        #expect(!item.isEnabled)
        item.set(true)
        #expect(item.isEnabled)
        item.set(false)
        #expect(!item.isEnabled)
        #expect(service.calls == ["register", "unregister"])
    }

    /// A refusal leaves the toggle showing what the system says, not what
    /// was asked for.
    @Test func aRefusalShowsTheSystemsAnswer() {
        let service = FakeService()
        service.refuses = true
        let item = LoginItem(service: service)
        item.set(true)
        #expect(!item.isEnabled)
    }

    /// System Settings can change it while the app is away; a refresh reads it.
    @Test func aChangeElsewhereIsReadOnRefresh() {
        let service = FakeService()
        let item = LoginItem(service: service)
        service.current = .requiresApproval
        #expect(!item.needsApproval)
        item.refresh()
        #expect(item.needsApproval)
        #expect(!item.isEnabled)
    }

    /// The app makes its login item as it starts, before it knows whether
    /// it is the copy that runs: making one reads nothing, so a copy that
    /// stops at a guard leaves the user's item where it was.
    @Test func makingOneReadsNothing() {
        let service = FakeService()
        service.current = .enabled
        let item = LoginItem(service: service)
        #expect(service.reads == 0)
        #expect(!item.isEnabled, "nothing is known until it is read")
        item.refresh()
        #expect(service.reads == 1)
        #expect(item.isEnabled)
    }

    /// The hosted unit tests and a copy told it may run beside another touch no
    /// login items; only the copy that runs on its own uses the system's.
    @Test func onlyTheCopyThatRunsOnItsOwnUsesTheSystems() {
        #expect(LoginItem.service(unitTests: false, besideAnotherCopy: false) is SystemLoginItems)
        #expect(LoginItem.service(unitTests: true, besideAnotherCopy: false) is NoLoginItems)
        #expect(LoginItem.service(unitTests: false, besideAnotherCopy: true) is NoLoginItems)
        #expect(LoginItem.service(unitTests: true, besideAnotherCopy: true) is NoLoginItems)
    }
}
