import Foundation
import Testing
@testable import QueueFocus

private func link(_ string: String) -> AppURL? {
    URL(string: string).flatMap(AppURL.init)
}

/// The scheme of the build under test, a Debug build's.
private let scheme = AppURL.scheme

@Suite struct AppURLTests {
    @Test func addTakesTheTextAndWhetherItIsCurrent() {
        #expect(link("\(scheme)://add?text=Write%20the%20report") == .add(text: "Write the report", asCurrent: false))
        #expect(link("\(scheme)://add?text=ship&now=1") == .add(text: "ship", asCurrent: true))
        #expect(link("\(scheme.uppercased())://ADD?text=ship&now=true") == .add(text: "ship", asCurrent: true))
        #expect(link("\(scheme)://add?text=ship&now=0") == .add(text: "ship", asCurrent: false))
        #expect(link("\(scheme)://add?text=first&text=second") == .add(text: "first", asCurrent: false))
        #expect(link("\(scheme)://add?text=%20%20") == nil, "nothing to add")
        #expect(link("\(scheme)://add") == nil)
    }

    @Test func showOpensAView() {
        #expect(link("\(scheme)://show") == .show(.queue))
        #expect(link("\(scheme)://show?view=board") == .show(.board))
        #expect(link("\(scheme)://show?view=add") == .show(.quickAdd))
        #expect(link("\(scheme)://show?view=settings") == nil)
    }

    @Test func nothingElseIsALink() {
        #expect(link("\(scheme)://complete") == nil, "no completing behind the user's back")
        #expect(link("\(scheme)://") == nil)
        #expect(link("https://add?text=ship") == nil)
        #expect(link("queuefocus://add?text=ship") == nil, "the installed app's, which a Debug build leaves to it")
    }
}

@MainActor
@Suite struct LinksTests {
    @Test func aLinkBeforeTheQueueIsOpenWaitsForIt() throws {
        var ignored: [URL] = []
        var followed: [AppURL] = []
        let links = Links { ignored.append($0) }
        links.receive([try #require(URL(string: "\(scheme)://add?text=a")), try #require(URL(string: "\(scheme)://nonsense"))])
        #expect(followed.isEmpty)
        #expect(ignored.map(\.absoluteString) == ["\(scheme)://nonsense"])
        links.open { followed.append($0) }
        #expect(followed == [.add(text: "a", asCurrent: false)])
        links.receive([try #require(URL(string: "\(scheme)://show?view=board"))])
        #expect(followed == [.add(text: "a", asCurrent: false), .show(.board)], "after that, at once")
    }
}

@MainActor
@Suite struct LinkFollowerTests {
    @Test func aLinkThatCannotAddSaysWhyEvenWhenAnotherFollows() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("qf-links-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let model = QueueModel(engine: try QueueEngine(dir: dir.path))
        var failures: [(String, String?)] = []
        var shown: [AppURL.View] = []
        let follower = LinkFollower(model: model, show: { shown.append($0) }, failed: { failures.append(($0, $1)) })
        // Markers and nothing else: no title left to add.
        follower.follow(.add(text: "#w @later", asCurrent: false))
        follower.follow(.add(text: "write notes", asCurrent: false))
        follower.follow(.show(.board))
        #expect(failures.count == 1)
        #expect(failures.first?.0 == "Could not add the task")
        #expect(failures.first?.1?.isEmpty == false, "with its reason, read before the next link cleared it")
        #expect(model.snapshot.current?.title == "write notes", "the first task is the one to do")
        #expect(shown == [.board])
    }
}

