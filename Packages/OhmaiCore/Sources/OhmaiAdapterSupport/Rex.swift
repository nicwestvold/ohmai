import Darwin
import Foundation

/// Where a session sits in Rex: its Rex session, window and block (Rex's word for a pane).
public struct RexPlace: Sendable, Equatable {
    public let session: String
    public let window: String
    public let block: String

    public init(session: String, window: String, block: String) {
        self.session = session
        self.window = window
        self.block = block
    }
}

/// Runs a `rex` command and returns its output, or nil if it failed. Faked in tests.
public protocol RexRunning: Sendable {
    func run(_ arguments: [String]) -> String?
}

/// Shows a session's block in the Rex app, through Rex's own command-line tool.
///
/// Reads only ids and process ids from Rex's replies, never commands, directories or screen
/// contents. Switching the app's session is an action the app runs only with Remote Control
/// on (Rex Settings → General); with it off, `show` fails and the caller just activates Rex.
public struct Rex: Sendable {
    let runner: any RexRunning

    public init(runner: some RexRunning) {
        self.runner = runner
    }

    /// The block whose terminal's first process is one of `chain`: the session's process
    /// and its parents, nearest first.
    public func place(containing chain: [Int32]) -> RexPlace? {
        let wanted = Set(chain)
        for session in sessions() {
            for (block, window) in blocks(in: session) where wanted.contains(firstProcess(of: block, in: session) ?? -1) {
                return RexPlace(session: session, window: window, block: block)
            }
        }
        return nil
    }

    /// The Rex app's connection to the server.
    public func appClient() -> String? {
        struct Reply: Decodable {
            struct Client: Decodable {
                struct Info: Decodable { let kind: String? }
                let client_id: String
                let info: Info?
            }
            let clients: [Client]
        }
        let clients = decode(Reply.self, ["client", "ls", "--json"])?.clients ?? []
        return clients.first { $0.info?.kind == "app" && Self.isID($0.client_id) }?.client_id
    }

    /// Switches the app to the place's session and window, then focuses its block.
    /// False when the app refused (Remote Control off) or anything else failed.
    @discardableResult
    public func show(_ place: RexPlace, on client: String) -> Bool {
        guard [place.session, place.window, place.block, client].allSatisfy(Self.isID),
              run(["-C", client, "do", "session.select", "session_id=\(place.session)", "window_id=\(place.window)"]) != nil
        else { return false }
        return run(["focus", place.block, "-s", place.session]) != nil
    }

    private func sessions() -> [String] {
        struct Reply: Decodable {
            struct Session: Decodable { let session_id: String }
            let sessions: [Session]
        }
        return (decode(Reply.self, ["ls", "--json", "--short=false"])?.sessions ?? []).map(\.session_id).filter(Self.isID)
    }

    /// Each block of the session with its window.
    private func blocks(in session: String) -> [(String, String)] {
        struct Reply: Decodable {
            struct Block: Decodable { let block_id: String; let window_id: String }
            let blocks: [Block]
        }
        return (decode(Reply.self, ["block", "ls", "-s", session, "--json", "--short=false"])?.blocks ?? [])
            .filter { Self.isID($0.block_id) && Self.isID($0.window_id) }
            .map { ($0.block_id, $0.window_id) }
    }

    /// The process the block's terminal started (`child`): the first one in its tree.
    private func firstProcess(of block: String, in session: String) -> Int32? {
        struct Reply: Decodable {
            struct Process: Decodable { let pid: Int32 }
            let child: Process?
        }
        return decode(Reply.self, ["block", "call", "process", "--block", block, "-s", session])?.child?.pid
    }

    private func decode<T: Decodable>(_ type: T.Type, _ arguments: [String]) -> T? {
        guard let output = run(arguments) else { return nil }
        return try? JSONDecoder().decode(type, from: Data(output.utf8))
    }

    /// Never start a Rex server: ohmai only talks to one that's already running.
    private func run(_ arguments: [String]) -> String? {
        runner.run(arguments + ["--autostart=false"])
    }

    /// Rex ids look like `session:01a2759a-…`: letters, digits and `-`, `_`, `:`, `.`.
    /// Anything else, or a leading `-`, is refused, so a reply can't turn into an option.
    static func isID(_ id: String) -> Bool {
        !id.isEmpty && id.count <= 128 && id.first != "-"
            && id.unicodeScalars.allSatisfy { $0.isASCII && (CharacterSet.alphanumerics.contains($0) || "-_:.".unicodeScalars.contains($0)) }
    }
}

/// Runs the `rex` binary of the running Rex Server: the same version as the server.
public struct RexProcess: RexRunning {
    /// Each call is a local request; Rex's own default limit is 10 seconds.
    static let timeout: TimeInterval = 2
    let executable: URL

    /// Nil unless `pid`'s executable is a `rex` binary that still exists.
    public init?(server pid: Int32) {
        var buffer = [CChar](repeating: 0, count: Int(MAXPATHLEN) * 4)
        guard proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 else { return nil }
        let path = String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
        guard URL(fileURLWithPath: path).lastPathComponent == "rex", FileManager.default.isExecutableFile(atPath: path)
        else { return nil }
        executable = URL(fileURLWithPath: path)
    }

    public func run(_ arguments: [String]) -> String? {
        BoundedCommand.run(executable, arguments, timeout: Self.timeout, unsetting: ["REX_CLIENT", "REX_BLOCK"])
    }
}
