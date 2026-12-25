/// Brings word of the sync server's answers from the engine's own thread to
/// the main actor, where the model takes them in. The engine keeps it.
final class SyncReplies: SyncReplyListener {
    private let take: @MainActor @Sendable () -> Void

    init(take: @escaping @MainActor @Sendable () -> Void) {
        self.take = take
    }

    func replyReady() {
        Task { @MainActor [take] in take() }
    }
}
