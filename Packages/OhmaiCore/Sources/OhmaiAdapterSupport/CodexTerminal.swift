import Darwin
import Foundation

/// A `codex` process running in a terminal: a client of Codex's app-server. Holds only
/// what matching needs, never the rest of its command line or its environment.
public struct CodexClient: Sendable, Equatable {
    public let pid: Int32
    /// The thread id of `codex resume <id>`, when that's how it was started.
    public let resumed: String?
    /// Its current folder.
    public let folder: String?

    public init(pid: Int32, resumed: String?, folder: String?) {
        self.pid = pid
        self.resumed = resumed
        self.folder = folder
    }
}

/// Finds the terminal `codex` process showing a Codex thread. The app-server that writes
/// the thread's rollout has no terminal, and it reports no clients, so this matches the
/// thread to its terminal process by the clues that process carries.
public enum CodexTerminal {
    /// `resume <thread>` on its command line decides it. Otherwise the one process whose
    /// current folder is the session's project. Two or more there is a guess: nil.
    public static func find(thread: String, project: String?, among clients: [CodexClient]) -> Int32? {
        if let exact = clients.first(where: { $0.resumed == thread }) { return exact.pid }
        guard let project = project.map(normalized) else { return nil }
        let here = clients.filter { $0.folder.map(normalized) == project }
        return here.count == 1 ? here[0].pid : nil
    }

    /// `codex … resume <uuid> …`: the thread id, or nil. Codex thread ids are UUIDs.
    public static func resumedThread(arguments: [String]) -> String? {
        guard let at = arguments.dropFirst().firstIndex(of: "resume"), at + 1 < arguments.count else { return nil }
        let id = arguments[at + 1]
        guard id.utf8.count == 36, UUID(uuidString: id) != nil else { return nil }
        return id.lowercased()
    }

    /// The terminal `codex` processes in `table`, read from the kernel.
    public static func clients(in table: some ProcessTable) -> [CodexClient] {
        let me = getuid()
        return table.entries.prefix(4096).compactMap { entry in
            guard entry.name == "codex", entry.hasTerminal, owner(of: entry.pid) == me else { return nil }
            let resumed = arguments(of: entry.pid).flatMap(resumedThread(arguments:))
            return CodexClient(pid: entry.pid, resumed: resumed, folder: folder(of: entry.pid))
        }
    }

    private static func normalized(_ path: String) -> String {
        URL(fileURLWithPath: path).standardizedFileURL.resolvingSymlinksInPath().path
    }

    private static func owner(of pid: Int32) -> uid_t? {
        var info = proc_bsdshortinfo()
        let size = Int32(MemoryLayout<proc_bsdshortinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDT_SHORTBSDINFO, 0, &info, size) == size else { return nil }
        return info.pbsi_uid
    }

    private static func folder(of pid: Int32) -> String? {
        var info = proc_vnodepathinfo()
        let size = Int32(MemoryLayout<proc_vnodepathinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, &info, size) == size else { return nil }
        let path = withUnsafeBytes(of: info.pvi_cdir.vip_path) { raw in
            String(decoding: raw.prefix { $0 != 0 }, as: UTF8.self)
        }
        return path.isEmpty ? nil : path
    }

    /// The first few arguments only. `KERN_PROCARGS2` also returns the environment,
    /// which is never read: parsing stops after the arguments.
    private static func arguments(of pid: Int32) -> [String]? {
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&mib, 3, nil, &size, nil, 0) == 0, size > MemoryLayout<Int32>.size else { return nil }
        size = min(size, 1 << 20)
        var buffer = [UInt8](repeating: 0, count: size)
        guard sysctl(&mib, 3, &buffer, &size, nil, 0) == 0, size > MemoryLayout<Int32>.size else { return nil }
        let count = buffer.withUnsafeBytes { Int($0.loadUnaligned(as: Int32.self)) }
        guard count > 0 else { return nil }
        var index = MemoryLayout<Int32>.size
        // The executable path, then padding, then argv.
        while index < size, buffer[index] != 0 { index += 1 }
        while index < size, buffer[index] == 0 { index += 1 }
        var arguments: [String] = []
        while arguments.count < min(count, 16), index < size {
            let start = index
            while index < size, buffer[index] != 0 { index += 1 }
            arguments.append(String(decoding: buffer[start..<index], as: UTF8.self))
            index += 1
        }
        return arguments
    }
}
