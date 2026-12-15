import Darwin
import Foundation

/// A tmux client: a `tmux` process attached to the server from a terminal.
public struct TmuxClient: Sendable, Equatable {
    public let pid: Int32
    /// Its terminal, such as `/dev/ttys004`: how `switch-client -c` names it.
    public let tty: String
    /// When it last had input, in seconds since 1970.
    public let activity: Int

    public init(pid: Int32, tty: String, activity: Int) {
        self.pid = pid
        self.tty = tty
        self.activity = activity
    }
}

/// Runs a tmux command and returns its output, or nil if it failed. Faked in tests.
public protocol TmuxRunning: Sendable {
    func run(_ arguments: [String]) -> String?
}

/// Shows a session's pane in an attached tmux client.
///
/// Asks tmux only for process ids, pane ids and client terminals, never pane contents or titles.
public struct Tmux: Sendable {
    let runner: any TmuxRunning

    public init(runner: some TmuxRunning) {
        self.runner = runner
    }

    /// Where `pid` runs inside tmux: the server, and the pane's first process (the one tmux started).
    /// Nil when it doesn't run under a tmux server.
    public static func locate(_ pid: Int32, in table: some ProcessTable) -> (server: Int32, panePid: Int32)? {
        let chain = TerminalHost.ancestors(of: pid, in: table)
        for (index, entry) in chain.enumerated().dropFirst() where entry.name == "tmux" && !entry.hasTerminal {
            return (entry.pid, chain[index - 1].pid)
        }
        return nil
    }

    /// The id (`%3`) of the pane whose first process is `panePid`. Nil unless the default
    /// server is the one at `server`: a server on another socket can't be reached this way.
    public func pane(server: Int32, panePid: Int32) -> String? {
        guard let reported = runner.run(["display-message", "-p", "#{pid}"]),
              Int32(reported.trimmingCharacters(in: .whitespacesAndNewlines)) == server,
              let panes = runner.run(["list-panes", "-a", "-F", "#{pane_pid} #{pane_id}"]) else { return nil }
        for line in panes.split(separator: "\n") {
            let fields = line.split(separator: " ")
            guard fields.count == 2, Int32(fields[0]) == panePid else { continue }
            let id = String(fields[1])
            return Self.isPaneID(id) ? id : nil
        }
        return nil
    }

    /// Attached clients, the most recently used first.
    public func clients() -> [TmuxClient] {
        guard let output = runner.run(["list-clients", "-F", "#{client_activity} #{client_pid} #{client_tty}"])
        else { return [] }
        return output.split(separator: "\n").compactMap { line in
            let fields = line.split(separator: " ")
            guard fields.count == 3, let activity = Int(fields[0]), let pid = Int32(fields[1]), pid > 0,
                  fields[2].hasPrefix("/dev/") else { return nil }
            return TmuxClient(pid: pid, tty: String(fields[2]), activity: activity)
        }
        .sorted { $0.activity > $1.activity }
    }

    /// Switches `client` to the pane's session, window and pane.
    @discardableResult
    public func show(pane: String, on client: TmuxClient) -> Bool {
        guard Self.isPaneID(pane) else { return false }
        return runner.run(["switch-client", "-c", client.tty, "-t", pane]) != nil
    }

    static func isPaneID(_ id: String) -> Bool {
        id.count > 1 && id.first == "%" && id.dropFirst().allSatisfy(\.isASCII) && id.dropFirst().allSatisfy(\.isNumber)
    }
}

/// Runs a tmux binary: the one the server runs, so the client speaks its protocol version,
/// or an installed one when that's gone.
public struct TmuxProcess: TmuxRunning {
    /// Long enough for a busy server; a hung one must not hold up the click.
    static let timeout: TimeInterval = 1
    /// Where package managers put tmux. An app opened from Finder has no shell `PATH`.
    static let installed = ["/opt/homebrew/bin/tmux", "/usr/local/bin/tmux", "/opt/local/bin/tmux", "/usr/bin/tmux"]
    let executable: URL

    /// A binary for the running tmux server `pid`, or nil if there's none.
    ///
    /// An upgrade deletes the binary a long-running server started from (Homebrew removes the
    /// old version's folder), and then the kernel no longer has its path. An installed binary
    /// of the next version still talks to it; `Tmux.pane` checks it reached that server.
    public init?(server pid: Int32) {
        var buffer = [CChar](repeating: 0, count: Int(MAXPATHLEN) * 4)
        if proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 {
            let path = String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
            if URL(fileURLWithPath: path).lastPathComponent == "tmux",
               FileManager.default.isExecutableFile(atPath: path) {
                executable = URL(fileURLWithPath: path)
                return
            }
        }
        guard let path = Self.installed.first(where: FileManager.default.isExecutableFile(atPath:)) else { return nil }
        executable = URL(fileURLWithPath: path)
    }

    public func run(_ arguments: [String]) -> String? {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        var environment = ProcessInfo.processInfo.environment
        environment["TMUX"] = nil
        environment["TMUX_PANE"] = nil
        process.environment = environment
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        // A hung server must not hold the read forever: ending the process closes the pipe.
        let deadline = DispatchWorkItem { [process] in if process.isRunning { process.terminate() } }
        DispatchQueue.global().asyncAfter(deadline: .now() + Self.timeout, execute: deadline)
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        deadline.cancel()
        guard process.terminationReason == .exit, process.terminationStatus == 0 else { return nil }
        return String(decoding: data, as: UTF8.self)
    }
}
