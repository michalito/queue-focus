import AppKit
import os

/// Opens the engine, puts the task in the menu bar and keeps the clock.
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    private(set) var model: QueueModel?
    /// Launch at login, as the gear menu and Settings both show it. Read once
    /// the launch is past its guards, and never by a copy that must leave the
    /// user's login items alone.
    let loginItem = LoginItem(service: LoginItem.service(unitTests: Launch.isRunningUnitTests,
                                                         besideAnotherCopy: Launch.allowsSecondInstance))
    /// The one drag in progress, shared by the windows.
    let drag = DragState()
    /// The Queue and Board windows, for the global shortcuts and links.
    let windows = AppWindows()
    /// The accessibility display settings the look follows. Read once the
    /// app is past the hosted tests' early return.
    private(set) lazy var display = Display()
    private var statusItem: StatusItemController?
    /// The floating add field, which ⌘N and the global shortcut open.
    private(set) var quickAdd: QuickAddController?
    private var flash: FlashController?
    private var notices: Notices?
    // Any web page can open a link: what it holds stays out of the log,
    // which keeps only a hash to match repeats by.
    private lazy var links = Links { [log] url in
        log.notice("ignored a link it does not know: \(url.absoluteString, privacy: .private(mask: .hash))")
    }
    private var ticker: Timer?
    /// SIGTERM's way into the main queue, kept while the app runs.
    private var terminationSignal: DispatchSourceSignal?
    /// Set by SIGTERM, whose quit asks nothing.
    private var quitBySignal = false
    /// Set while the user is asked about unsaved settings at quit.
    private var askingAboutSettings = false
    private var theme: Theme?
    private let log = Logger(subsystem: "org.queuefocus.QueueFocus", category: "app")

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Hosted unit tests run inside this app; they make engines of their
        // own, and must never tick the user's.
        guard !Launch.isRunningUnitTests else { return }
        guard !Launch.anotherInstanceIsRunning else {
            log.notice("another Queue Focus is already running; quitting")
            NSApp.terminate(nil)
            return
        }

        let dir = Launch.dataDir
        let engine: QueueEngine
        do {
            engine = try QueueEngine(dir: dir)
        } catch {
            // The task file is not replaced with an empty queue: say why and stop.
            Alerts.show(
                "Queue Focus cannot read its tasks",
                "\(QueueModel.describe(error))\n\nRepair or move the file in \(dir), then open Queue Focus again.",
                style: .critical
            )
            NSApp.terminate(nil)
            return
        }

        let model = QueueModel(engine: engine)
        self.model = model
        // This is the copy that runs: its login item can be read.
        loginItem.refresh()
        IntentHost.model = model
        let statusItem = StatusItemController(model: model, loginItem: loginItem, windows: windows, display: display,
                                              defaults: .standard, quit: { NSApp.terminate(nil) })
        self.statusItem = statusItem
        display.didChange = { statusItem.update() }
        quickAdd = QuickAddController(model: model, display: display)
        let flash = FlashController(options: { [display] in display.options })
        self.flash = flash
        model.presentFlash = { [weak flash] event in flash?.show(event) }
        NotificationCenter.default.addObserver(self, selector: #selector(screensDidChange),
                                               name: NSApplication.didChangeScreenParametersNotification, object: nil)
        let notices = Notices(model: model, notifier: makeNotifier(), popoverIsShown: { statusItem.isPopoverShown },
                              showPopover: { statusItem.showPopover() })
        self.notices = notices
        // The record a Done note from before could undo went with the app.
        notices.withdrawDone()
        model.didReport = { problems in
            notices.report(problems)
        }
        if Launch.installsHotkeys {
            Hotkey.install { [weak self] in self?.perform($0) }
        }
        model.didChange = { [weak self] in self?.modelDidChange() }
        modelDidChange()
        startTicking(model)
        quitOnTerminationSignal()

        if let warning = engine.openWarning() {
            Alerts.show("Queue Focus could not read its settings", warning, style: .warning)
        }
        FlashPreview.schedule(FlashPreview.events(.standard), on: flash)
        #if DEBUG
        ShowAtLaunch.schedule(.standard, windows: windows, quickAdd: quickAdd, popover: { statusItem.showPopover() })
        changeSettingsOnSignal(model)
        #endif
        links.open { [weak self] in self?.follow($0) }
    }

    /// Notification Center's, unless `-notifications off` asks for none.
    private func makeNotifier() -> Notifier {
        guard UserDefaults.standard.string(forKey: "notifications") != "off" else { return SilentNotifier() }
        let notifier = SystemNotifier()
        notifier.onUndo = { [weak self] id in
            self?.notices?.undo(id: id)
        }
        return notifier
    }

    private func perform(_ hotkey: Hotkey) {
        switch hotkey {
        case .toggleQueue:
            windows.toggle(WindowID.queue)
        case .showBoard:
            windows.show(WindowID.board)
        case .quickAdd:
            quickAdd?.show()
        case .completeCurrent:
            notices?.completeCurrent()
        }
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        links.receive(urls)
    }

    private func follow(_ link: AppURL) {
        guard let model, let notices else { return }
        LinkFollower(model: model, show: { [weak self] view in
            switch view {
            case .queue: self?.windows.show(WindowID.queue)
            case .board: self?.windows.show(WindowID.board)
            case .quickAdd: self?.quickAdd?.show()
            }
        }, failed: { title, reason in
            notices.failed(title, reason)
        }).follow(link)
    }

    /// A flash drawn for a screen that has since changed goes at once.
    @objc private func screensDidChange(_ notification: Notification) {
        flash?.clear()
    }

    /// System Settings can change the login item while the app is away. A
    /// copy that stopped at a guard has no model, and must not read it. The
    /// popover and the windows make the app active as they open, and that is
    /// a good time to hear from the sync server.
    func applicationDidBecomeActive(_ notification: Notification) {
        guard let model else { return }
        loginItem.refresh()
        model.askServerSoon()
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let model else { return .terminateNow }
        let cause: QuitGate.Cause = quitBySignal ? .signal : Launch.quitIsTheSystems ? .system : .user
        // Asked to quit again while the user is asked about the settings.
        // From a menu, the Dock or a script, that answers for them: Quit
        // Anyway, and the first quit goes on. The system's quit goes ahead
        // here and now, asking nothing, rather than turn a logout down.
        if askingAboutSettings && cause == .user {
            NSApp.abortModal()
            return .terminateCancel
        }
        if askingAboutSettings {
            log.notice("the system's quit goes ahead while asking about the settings")
        }
        log.notice("quitting, asked by \(cause.rawValue, privacy: .public)")
        // Settings are written a moment after they change; this is the one
        // time that wait cannot be afforded.
        let gate = QuitGate(
            flush: { model.flush() },
            unsavedProblem: { model.settingsUnsavedProblem },
            ask: { [unowned self] problem in askAboutUnsavedSettings(problem) },
            log: { [log] problem in log.error("\(problem, privacy: .public)") }
        )
        switch gate.decide(cause) {
        case .stay(let problem, let others):
            // The quit's write took the outage's one telling: show it again.
            if let problem {
                model.showSettingsProblem(problem)
            }
            model.report(others)
            return .terminateCancel
        case .quit:
            ticker?.invalidate()
            notices?.withdrawDone()
            return .terminateNow
        }
    }

    /// Ask whether to quit with the settings unsaved. A quit asked for again
    /// while this is up ends it as Quit Anyway.
    private func askAboutUnsavedSettings(_ problem: String) -> QuitGate.Choice {
        askingAboutSettings = true
        defer { askingAboutSettings = false }
        let alert = NSAlert()
        alert.messageText = "Your settings could not be saved"
        alert.informativeText = "\(problem)\n\nIf you quit now, the changes made since they were last saved are lost."
        alert.alertStyle = .warning
        alert.addButton(withTitle: "Try Again")
        // A button named Cancel answers Escape.
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Quit Anyway").hasDestructiveAction = true
        // A quit while this is up reaches the delegate, which lets the
        // system's go ahead; AppKit would otherwise turn it down unasked.
        alert.window.preventsApplicationTerminationWhenModal = false
        log.notice("quitting waits: asking about the unsaved settings")
        NSApp.activate()
        switch alert.runModal() {
        case .alertFirstButtonReturn: return .tryAgain
        case .alertSecondButtonReturn: return .stay
        default: return .quitAnyway
        }
    }

    /// SIGTERM, from `kill`, an installer or launchd, quits as the menu's
    /// Quit does, so the settings are written first; but it asks nothing,
    /// and arriving while the user is asked, it answers Quit Anyway. It is
    /// heard off the main queue and handed to the main run loop in its
    /// common modes, which a quit alert's modal loop runs even when it was
    /// entered from a block on the main queue, a queue not drained inside
    /// one of its own blocks.
    private func quitOnTerminationSignal() {
        signal(SIGTERM, SIG_IGN)
        let quit: @MainActor @Sendable () -> Void = { [weak self] in self?.quitForSignal() }
        let source = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .global(qos: .userInitiated))
        // Sendable, so it is not taken for main-actor code, which a check
        // would stop on the queue it runs on.
        source.setEventHandler { @Sendable in
            CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.commonModes.rawValue) {
                MainActor.assumeIsolated { quit() }
            }
            CFRunLoopWakeUp(CFRunLoopGetMain())
        }
        source.resume()
        terminationSignal = source
    }

    #if DEBUG
    private var settingsChange: DispatchSourceSignal?

    /// Debug builds turn the timer's display over on SIGUSR1: a settings
    /// change the writer has yet to write, made when a script says, for
    /// scripts/check-mac-quit.sh to quit on.
    private func changeSettingsOnSignal(_ model: QueueModel) {
        signal(SIGUSR1, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: SIGUSR1, queue: .main)
        source.setEventHandler { @Sendable in
            MainActor.assumeIsolated {
                var settings = model.settings
                settings.showTimer.toggle()
                model.setSettings(settings)
            }
        }
        source.resume()
        settingsChange = source
        log.notice("debug: SIGUSR1 changes a setting")
    }
    #endif

    private func quitForSignal() {
        if askingAboutSettings {
            log.notice("a signal answers the quit alert: quit anyway")
            NSApp.abortModal()
            return
        }
        // Only for this quit: one AppKit turns down comes back here, and must
        // not leave a later quit of the user's taken for a signal's.
        quitBySignal = true
        defer { quitBySignal = false }
        NSApp.terminate(nil)
    }

    /// One tick a second, in every run loop mode so an open menu does not
    /// hold it up. The tick writes changed settings and keeps the reminder.
    private func startTicking(_ model: QueueModel) {
        let timer = Timer(timeInterval: 1, repeats: true) { _ in
            MainActor.assumeIsolated { model.tick() }
        }
        timer.tolerance = 0.1
        RunLoop.main.add(timer, forMode: .common)
        ticker = timer
    }

    private func modelDidChange() {
        statusItem?.update()
        notices?.modelDidChange()
        guard let model, model.settings.theme != theme else { return }
        theme = model.settings.theme
        NSApp.appearance = switch model.settings.theme {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
    }
}

/// What the app needs to know about how it was started.
enum Launch {
    /// Inside a hosted unit test run.
    static var isRunningUnitTests: Bool {
        ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
    }

    /// Where this copy keeps its data. A Debug build is an app of its own to
    /// macOS, with its own identifier, defaults, login item and link scheme;
    /// it keeps a queue of its own too. On the installed app's, whichever of
    /// the two started second would find the data in use and quit.
    static var dataDir: String {
        #if DEBUG
        defaultDataDir() + "-debug"
        #else
        defaultDataDir()
        #endif
    }

    /// Run beside another copy, on data of its own, as the UI tests run:
    /// `-allowSecondInstance YES`.
    static var allowsSecondInstance: Bool {
        UserDefaults.standard.bool(forKey: "allowSecondInstance")
    }

    /// Debug builds started with `-skipHotkeys YES`, as scripts/check-mac-quit.sh
    /// starts them, leave the global shortcuts alone: the installed app may
    /// run too, and a key that two apps hold acts in both.
    static var installsHotkeys: Bool {
        #if DEBUG
        !UserDefaults.standard.bool(forKey: "skipHotkeys")
        #else
        true
        #endif
    }

    /// A quit the system sends as the user logs out, restarts or shuts down
    /// says why; one from a menu, the Dock or a script does not.
    static var quitIsTheSystems: Bool {
        guard let event = NSAppleEventManager.shared().currentAppleEvent,
              event.eventClass == AEEventClass(kCoreEventClass),
              event.eventID == AEEventID(kAEQuitApplication)
        else { return false }
        return event.attributeDescriptor(forKeyword: AEKeyword(kAEQuitReason)) != nil
    }

    /// Two copies would be two engines on one task file. LaunchServices stops
    /// a second launch of the same app bundle, but not of a second copy of it,
    /// such as one on the disk image beside the installed one. UI tests use
    /// their own data and pass `-allowSecondInstance YES`.
    static var anotherInstanceIsRunning: Bool {
        guard !allowsSecondInstance,
              let id = Bundle.main.bundleIdentifier
        else { return false }
        return NSRunningApplication.runningApplications(withBundleIdentifier: id)
            .contains { $0 != .current }
    }
}

@MainActor
enum Alerts {
    /// An alert in front of everything else; a menu bar app is never in front
    /// on its own.
    static func show(_ message: String, _ information: String, style: NSAlert.Style) {
        let alert = NSAlert()
        alert.messageText = message
        alert.informativeText = information
        alert.alertStyle = style
        // A quit, a signal's or the system's, is not turned down for it.
        alert.window.preventsApplicationTerminationWhenModal = false
        NSApp.activate()
        alert.runModal()
    }
}
