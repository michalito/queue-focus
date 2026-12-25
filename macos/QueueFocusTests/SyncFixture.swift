import Foundation

/// A data directory set up for sync, as `qf-sync setup` leaves it. Unless one
/// is given, its server is never there, and the queue stays offline. Removed
/// with the fixture.
struct SyncDirectory {
    let url: URL

    init(server: String = "http://127.0.0.1:1") throws {
        url = FileManager.default.temporaryDirectory
            .appendingPathComponent("qf-sync-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        let device = UUID().uuidString.lowercased()
        let envelope: [String: Any] = [
            "version": 1, "device": device, "server_time": 0, "wall_time": 0,
            "pending": [], "handles": [:], "next_handle": 1, "recovery": [], "suspension": NSNull(),
            "confirmed": [
                "version": 1, "dataset": UUID().uuidString, "generation": UUID().uuidString,
                "revision": 1, "history": String(repeating: "0", count: 64), "initialized": true,
                "tasks": [], "focus": ["version": Self.focusVersion, "session": NSNull()], "undo": NSNull(),
            ],
        ]
        let config: [String: Any] = [
            "version": 1, "url": server, "device": device,
            "token": "localtest", "allow_loopback_http": true,
        ]
        for (name, value) in [("sync-state.json", envelope), ("sync-config.json", config)] {
            let file = url.appendingPathComponent(name)
            try JSONSerialization.data(withJSONObject: value).write(to: file)
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
        }
    }

    /// The same for every queue, for a server to know without being told.
    static let focusVersion = UUID().uuidString.lowercased()

    func remove() {
        try? FileManager.default.removeItem(at: url)
    }
}

/// A sync server that refuses every change, as made too late: its queue is
/// always the empty one `SyncDirectory` starts from. It runs for as long as
/// the tests do.
final class RefusingSyncServer: Sendable {
    static let reason = "The queue changed on another device. Review this change."
    let url: String
    /// Every answer passes through it, once it is open.
    private let gate = DispatchSemaphore(value: 0)

    struct CannotListen: Error {}

    /// A server that is `held` takes requests, and answers once it is let go.
    init(held: Bool = false) throws {
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let bound = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(listener, $0, size) == 0 && listen(listener, 8) == 0 && getsockname(listener, $0, &size) == 0
            }
        }
        guard listener >= 0, bound else { throw CannotListen() }
        url = "http://127.0.0.1:\(UInt16(bigEndian: address.sin_port))"
        if !held { letGo() }
        Thread.detachNewThread { [gate] in
            while true {
                let client = accept(listener, nil, nil)
                guard client >= 0 else { return }
                // A client that has gone is an error to write to, not a
                // signal, which would end the tests.
                var on: Int32 = 1
                setsockopt(client, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
                if let request = Self.request(on: client) {
                    gate.wait()
                    gate.signal()
                    let answer = [UInt8](Self.answer(to: request))
                    var sent = 0
                    while sent < answer.count {
                        let more = answer[sent...].withUnsafeBytes { write(client, $0.baseAddress, $0.count) }
                        guard more > 0 else { break }
                        sent += more
                    }
                }
                close(client)
            }
        }
    }

    func letGo() {
        gate.signal()
    }

    /// The device a request comes from and its JSON body, once both are in.
    private static func request(on client: Int32) -> (device: String, body: [String: Any])? {
        var received = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while true {
            let count = read(client, &buffer, buffer.count)
            guard count > 0 else { return nil }
            received.append(contentsOf: buffer[..<count])
            guard let end = received.range(of: Data("\r\n\r\n".utf8)) else { continue }
            var headers: [String: String] = [:]
            for line in String(decoding: received[..<end.lowerBound], as: UTF8.self).components(separatedBy: "\r\n") {
                let parts = line.split(separator: ":", maxSplits: 1)
                guard parts.count == 2 else { continue }
                headers[parts[0].lowercased()] = parts[1].trimmingCharacters(in: .whitespaces)
            }
            let body = received[end.upperBound...]
            guard let length = headers["content-length"].flatMap({ Int($0) }), body.count >= length,
                  let device = headers["x-queue-focus-device"],
                  let json = try? JSONSerialization.jsonObject(with: Data(body)) as? [String: Any]
            else { continue }
            return (device, json)
        }
    }

    private static func answer(to request: (device: String, body: [String: Any])) -> Data {
        var snapshot = request.body["checkpoint"] as? [String: Any] ?? [:]
        snapshot.merge([
            "version": 1, "initialized": true, "tasks": [], "undo": NSNull(),
            "focus": ["version": SyncDirectory.focusVersion, "session": NSNull()],
        ]) { _, new in new }
        let command = request.body["command"] as? [String: Any]
        let receipt = command?["id"].map { id in
            ["command": id, "outcome": ["status": "rejected", "reason": ["code": "conflict"]]]
        }
        let response: [String: Any] = [
            "version": 1, "device": request.device, "server_time": Int(Date().timeIntervalSince1970),
            "snapshot": snapshot, "receipt": receipt ?? NSNull(),
        ]
        let body = (try? JSONSerialization.data(withJSONObject: response)) ?? Data()
        return Data("HTTP/1.1 200 OK\r\nContent-Length: \(body.count)\r\nConnection: close\r\n\r\n".utf8) + body
    }
}
