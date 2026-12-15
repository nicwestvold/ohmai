import Darwin
import Foundation

/// One process, as far as finding its terminal needs. Never its arguments or environment.
public struct ProcessEntry: Sendable, Equatable {
    public let pid: Int32
    public let parent: Int32
    /// The kernel's short command name, such as `tmux` or `zsh`.
    public let name: String
    /// Whether it has a controlling terminal. A tmux server has none; its clients do.
    public let hasTerminal: Bool

    public init(pid: Int32, parent: Int32, name: String, hasTerminal: Bool) {
        self.pid = pid
        self.parent = parent
        self.name = name
        self.hasTerminal = hasTerminal
    }
}

/// A snapshot of running processes. Faked in tests.
public protocol ProcessTable: Sendable {
    func entry(_ pid: Int32) -> ProcessEntry?
    var entries: [ProcessEntry] { get }
}

/// Finds the app that shows a session's terminal, so a click can bring it forward.
public enum TerminalHost {
    /// Deep enough for any real process tree; a guard against cycles in a bad snapshot.
    static let maxDepth = 64

    /// Walks up from `pid` and returns the first ancestor `resolve` accepts.
    ///
    /// A session inside tmux runs under the tmux server, which runs outside any terminal.
    /// Then the search continues from tmux's attached clients, which each run in one.
    /// Which client shows the session isn't known here, so the first that resolves wins.
    public static func find<Host>(
        for pid: Int32, in table: some ProcessTable, resolve: (Int32) -> Host?
    ) -> Host? {
        var throughTmux = false
        for entry in ancestors(of: pid, in: table) {
            if let host = resolve(entry.pid) { return host }
            if entry.name == "tmux" && !entry.hasTerminal {
                throughTmux = true
                break
            }
        }
        guard throughTmux else { return nil }
        let clients = table.entries.filter { $0.name == "tmux" && $0.hasTerminal }.sorted { $0.pid > $1.pid }
        for client in clients {
            for entry in ancestors(of: client.pid, in: table) {
                if let host = resolve(entry.pid) { return host }
            }
        }
        return nil
    }

    /// The process and its parents, nearest first, stopping before launchd.
    public static func ancestors(of pid: Int32, in table: some ProcessTable) -> [ProcessEntry] {
        var chain: [ProcessEntry] = []
        var seen = Set<Int32>()
        var current = pid
        while current > 1, chain.count < maxDepth, seen.insert(current).inserted,
              let entry = table.entry(current) {
            chain.append(entry)
            current = entry.parent
        }
        return chain
    }
}

/// The kernel's process table, read once with `sysctl(KERN_PROC_ALL)`.
public struct DarwinProcessTable: ProcessTable {
    public let entries: [ProcessEntry]
    private let byPid: [Int32: ProcessEntry]

    public init() {
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_ALL, 0]
        var size = 0
        var list: [ProcessEntry] = []
        // The table can grow between sizing and reading: retry with room to spare.
        for _ in 0..<3 {
            guard sysctl(&mib, 3, nil, &size, nil, 0) == 0 else { break }
            size += size / 8
            var buffer = [kinfo_proc](repeating: kinfo_proc(), count: size / MemoryLayout<kinfo_proc>.stride)
            var filled = buffer.count * MemoryLayout<kinfo_proc>.stride
            if sysctl(&mib, 3, &buffer, &filled, nil, 0) == 0 {
                list = buffer.prefix(filled / MemoryLayout<kinfo_proc>.stride).map(Self.entry)
                break
            }
            guard errno == ENOMEM else { break }
        }
        entries = list
        byPid = Dictionary(list.map { ($0.pid, $0) }, uniquingKeysWith: { first, _ in first })
    }

    public func entry(_ pid: Int32) -> ProcessEntry? { byPid[pid] }

    private static func entry(_ info: kinfo_proc) -> ProcessEntry {
        var comm = info.kp_proc.p_comm
        let name = withUnsafeBytes(of: &comm) { raw in
            String(decoding: raw.prefix(while: { $0 != 0 }), as: UTF8.self)
        }
        return ProcessEntry(
            pid: info.kp_proc.p_pid, parent: info.kp_eproc.e_ppid, name: name,
            hasTerminal: info.kp_eproc.e_tdev != -1)
    }
}
