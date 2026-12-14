import Foundation
import OhmaiClaudeAdapter
import OhmaiCore
import OhmaiPiAdapter

/// A long tool call can leave status unchanged while transcripts keep growing.
/// Reads modification times only, never transcript contents.
/// Run on the pipe reader's queue. Cache at most one lookup per active session
/// between full process checks, even during a stream of unrelated Codex updates.
struct TranscriptWrites: Sendable {
    private let claude: ClaudeTranscriptActivity
    private let piDirectory: URL
    private var cache: [SessionKey: Int64] = [:]
    private var lastCheck: Int64?

    init(home: URL) {
        claude = ClaudeTranscriptActivity(projects: home.appending(path: ".claude/projects"))
        piDirectory = home.appending(path: "Library/Application Support/ohmai/pi")
    }

    mutating func supplement(_ input: WatchSnapshot) -> WatchSnapshot {
        guard let checked = input.checked_at_ms else { return input }
        if checked != lastCheck {
            cache.removeAll(keepingCapacity: true)
            lastCheck = checked
        }
        var result = input
        var current = Set<SessionKey>()
        let now = Date.now
        for (i, report) in input.reports.enumerated() where report.coverage == "complete" {
            guard let agent = Agent(rawValue: report.provider), agent != .codex else { continue }
            for (j, row) in report.sessions.enumerated() {
                // No age threshold: user preferences live on the main actor, and a
                // cached lookup per busy session per process check is cheap.
                guard row.liveness == "alive", row.activity == "working",
                      let pid = row.pid, pid > 0, let stamp = row.last_evidence_at_ms
                else { continue }
                let key = SessionKey(agent: agent, sessionId: row.id, pid: pid)
                current.insert(key)
                if cache[key] == nil {
                    guard cache.count < 1024 else { continue }
                    let write = agent == .claude
                        ? claude.lastWrite(sessionId: key.sessionId)
                        : PiStatusFile.lastWrite(for: key, directory: piDirectory)
                    if let write, write <= now {
                        cache[key] = Int64(write.timeIntervalSince1970 * 1000)
                    } else {
                        cache[key] = stamp
                    }
                }
                result.reports[i].sessions[j].last_evidence_at_ms = max(stamp, cache[key] ?? stamp)
            }
        }
        for key in cache.keys where !current.contains(key) { cache[key] = nil }
        return result
    }
}
