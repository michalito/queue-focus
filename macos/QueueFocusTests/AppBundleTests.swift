import Foundation
import Testing
@testable import QueueFocus

/// What the build puts in the app's bundle.
@Suite struct AppBundleTests {
    /// Xcode compiles `AppIcon.icon` into Assets.car, as the layers macOS 26 on draws and the
    /// flat sizes earlier versions draw, and puts a few sizes in AppIcon.icns for tools that
    /// cannot read Assets.car. Without the setting naming it, the app keeps the generic icon
    /// and builds without a word.
    @Test func theAppHasItsIcon() {
        #expect(Bundle.main.object(forInfoDictionaryKey: "CFBundleIconName") as? String == "AppIcon")
        #expect(Bundle.main.object(forInfoDictionaryKey: "CFBundleIconFile") as? String == "AppIcon")
        #expect(Bundle.main.url(forResource: "AppIcon", withExtension: "icns") != nil)
        #expect(Bundle.main.url(forResource: "Assets", withExtension: "car") != nil)
    }

    /// The tests run in the Debug build. Sharing the installed app's identifier, macOS could
    /// open it in that app's place, as it did after a Homebrew upgrade; sharing the scheme, a
    /// link could. Sharing the data, one of the two could not start while the other ran.
    @Test func aDebugBuildIsAnAppOfItsOwn() throws {
        #expect(Bundle.main.bundleIdentifier == "org.queuefocus.QueueFocus.Debug")
        #expect(Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String == "Queue Focus Debug")
        let links = try #require(Bundle.main.object(forInfoDictionaryKey: "CFBundleURLTypes") as? [[String: Any]])
        let schemes = links.flatMap { $0["CFBundleURLSchemes"] as? [String] ?? [] }
        #expect(schemes == ["queuefocus-debug"])
        #expect(AppURL.schemes.isSuperset(of: schemes), "and the app follows its links")
        #expect(URL(filePath: Launch.dataDir).lastPathComponent == "queue-focus-debug")
    }
}
