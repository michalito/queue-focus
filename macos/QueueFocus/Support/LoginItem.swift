import os
import ServiceManagement

/// What `LoginItem` asks of the system, so tests can stand in for it without
/// registering anything.
@MainActor
protocol LoginItemService {
    var status: SMAppService.Status { get }
    func register() throws
    func unregister() throws
}

/// The system's login items, as this copy of the app sees them. Reading the
/// status points the user's item at the copy that reads it, so nothing is
/// read until asked: the service is fetched for each call.
@MainActor
struct SystemLoginItems: LoginItemService {
    var status: SMAppService.Status { SMAppService.mainApp.status }
    func register() throws { try SMAppService.mainApp.register() }
    func unregister() throws { try SMAppService.mainApp.unregister() }
}

/// No login items at all, for a copy that must leave the user's alone.
@MainActor
struct NoLoginItems: LoginItemService {
    let status = SMAppService.Status.notRegistered
    func register() throws {}
    func unregister() throws {}
}

/// Opening Queue Focus at login, through the system's login items. One
/// instance for the app, so the gear menu and Settings always show the same
/// thing; it reads the system again after every change and whenever the app
/// comes forward, since System Settings can change it too. Making one reads
/// nothing: the app reads once it knows it is the copy that runs.
@MainActor
@Observable
final class LoginItem {
    private(set) var isEnabled = false
    /// Registered, but waiting for the user to allow it in System Settings.
    private(set) var needsApproval = false
    private let service: LoginItemService
    private let log = Logger(subsystem: "org.queuefocus.QueueFocus", category: "login")

    init(service: LoginItemService) {
        self.service = service
    }

    /// The login items a copy of the app may touch: none for the hosted unit
    /// tests, or for a copy run beside the user's own (`-allowSecondInstance
    /// YES`, as the UI tests and development builds run). Either would take
    /// the user's item for itself by so much as reading it.
    static func service(unitTests: Bool, besideAnotherCopy: Bool) -> LoginItemService {
        unitTests || besideAnotherCopy ? NoLoginItems() : SystemLoginItems()
    }

    func refresh() {
        let status = service.status
        isEnabled = status == .enabled
        needsApproval = status == .requiresApproval
    }

    func set(_ enabled: Bool) {
        do {
            if enabled {
                try service.register()
            } else {
                try service.unregister()
            }
        } catch {
            log.error("could not \(enabled ? "add" : "remove", privacy: .public) the login item: \(error.localizedDescription, privacy: .public)")
        }
        refresh()
    }

    func openSystemSettings() {
        SMAppService.openSystemSettingsLoginItems()
    }
}
