#if DEBUG
import Foundation
import OhmaiCore

extension WatchSnapshot {
    /// Synthetic UI benchmark only. Input timestamps survive repeated snapshots.
    /// The writer's PID identifies a process, not a Codex conversation.
    public func preview(now: Date, prefs: Prefs) -> LeaseBook {
        var book = LeaseBook()
        for report in reports where report.coverage == "complete" {
            guard let agent = Agent(rawValue: report.provider) else { continue }
            for row in report.sessions where row.liveness == "alive" {
                guard let pid = row.pid, pid > 0 else { continue }
                let activity: Activity
                switch (agent, row.activity, row.turn) {
                case (_, "waiting", _): activity = .waiting
                case (.codex, "unknown", "open"), (.claude, "working", _), (.pi, "working", _): activity = .busy
                default: continue
                }
                guard let timestamp = row.last_evidence_at_ms else { continue }
                let evidence = Date(timeIntervalSince1970: Double(timestamp) / 1000)
                guard evidence <= now, now.timeIntervalSince(evidence) <= prefs.busyQuietLimit else { continue }
                let key = SessionKey(agent: agent, sessionId: row.id, pid: agent == .codex ? 0 : pid)
                let since = row.activity_since_ms.map { Date(timeIntervalSince1970: Double($0) / 1000) }
                book.apply(ActivityEvent(session: key, activity: activity, at: evidence, since: since), now: now)
            }
        }
        book.prune(at: now, prefs: prefs)
        return book
    }
}
#endif
