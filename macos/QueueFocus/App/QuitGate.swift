/// What stands between a quit and the app going: settings a write could not
/// put in their file. A user who quits is asked whether to try again, quit
/// anyway, or stay. A quit sent by the system as the user logs out, restarts
/// or shuts down, or by a signal, waits for no answer: nobody may be there to
/// give one, and the settings are not worth stalling a restart for.
@MainActor
struct QuitGate {
    /// Who asked for the quit.
    enum Cause: String {
        /// The menu's Quit, the Dock's, or a script's quit event.
        case user
        /// Logging out, restarting or shutting down.
        case system
        /// SIGTERM, from `kill`, an installer or launchd.
        case signal
    }

    /// What the user answers about settings that could not be saved.
    enum Choice {
        case tryAgain
        case quitAnyway
        case stay
    }

    enum Outcome: Equatable {
        case quit
        /// Stay, showing why the settings are still unsaved, if they are,
        /// and the other problems the quit's write told.
        case stay(problem: String?, others: [String])
    }

    /// Writes what is not yet written; returns the problems it tells.
    let flush: () -> [String]
    /// Why the settings are not in their file, if they are not.
    let unsavedProblem: () -> String?
    /// Asks the user, given why.
    let ask: (String) -> Choice
    /// Keeps what there is no longer anywhere to show.
    let log: (String) -> Void

    /// What a quit with the settings unsaved leaves in the log.
    static let lost = "the settings could not be saved: changes made since they last were are lost"

    func decide(_ cause: Cause) -> Outcome {
        var told: [String] = []
        writing: while true {
            told += flush()
            guard let problem = unsavedProblem() else { break }
            guard cause == .user else {
                told.append(Self.lost)
                break
            }
            switch ask(problem) {
            case .tryAgain:
                continue writing
            case .quitAnyway:
                told.append(Self.lost)
                break writing
            case .stay:
                // The clock goes on writing while the user is asked, and a
                // write may have landed since.
                return .stay(problem: unsavedProblem(), others: told.filter { $0 != problem })
            }
        }
        told.forEach(log)
        return .quit
    }
}
