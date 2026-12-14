import Foundation
import OhmaiCore

extension WatchSnapshot {
    /// Only incomplete coverage needs independent observation. Rechecking
    /// process identity renews the signal, never the quiet limit or waiting cap.
    public func apply(
        to book: inout LeaseBook, swiftProviders: Set<Agent>, now: Date, prefs: Prefs
    ) -> Set<Agent> {
        var fallback = Set<Agent>()
        var events: [(event: ActivityEvent, evidence: Date)] = []
        let checked = checked_at_ms.map { Date(timeIntervalSince1970: Double($0) / 1000) }
        for report in reports {
            guard let agent = Agent(rawValue: report.provider) else { continue }
            if report.coverage == "partial" || report.coverage == "unavailable" {
                fallback.insert(agent)
                continue
            }
            guard report.coverage == "complete" else { continue }
            for row in report.sessions {
                guard let event = row.event(for: agent, checked: checked, now: now) else { continue }
                events.append(event)
            }
        }

        // Withdraw vanished sessions and clear ownership transitions. A newly
        // started Swift adapter must establish its own evidence from disk.
        let retained = swiftProviders.intersection(fallback)
        let present = Set(events.lazy.map { $0.event.session })
        for key in book.leasesBySession.keys where !retained.contains(key.agent) {
            if fallback.contains(key.agent) || swiftProviders.contains(key.agent) || !present.contains(key) {
                book.apply(ActivityEvent(session: key, activity: .gone, at: now), now: now)
            }
        }
        for (event, evidence) in events {
            // Stream sequence orders whole snapshots. A file replacement can
            // move the source time backwards. Discard the previous claim so
            // LeaseBook's out-of-order event guard cannot keep a stale lease.
            if let prior = book.leasesBySession[event.session], prior.lastSignalAt > event.at {
                book.apply(ActivityEvent(session: event.session, activity: .gone, at: now), now: now)
            }
            book.apply(event, now: now, lastEvidenceAt: evidence)
        }
        book.prune(at: now, prefs: prefs)
        return fallback
    }
}

private extension WatchSnapshot.Session {
    func event(for agent: Agent, checked: Date?, now: Date) -> (ActivityEvent, Date)? {
        guard liveness == "alive", let pid, pid > 0, let last_evidence_at_ms else { return nil }
        let evidence = Date(timeIntervalSince1970: Double(last_evidence_at_ms) / 1000)
        let since = activity_since_ms.map { Date(timeIntervalSince1970: Double($0) / 1000) }
        guard evidence <= now, (since ?? evidence) <= evidence else { return nil }
        let state: Activity
        switch (agent, activity, turn) {
        case (.claude, "waiting", _), (.pi, "waiting", _):
            guard since != nil else { return nil }
            state = .waiting
        case (.claude, "working", _), (.pi, "working", _), (.codex, "unknown", "open"):
            state = .busy
        default: return nil
        }
        // One Codex writer can own several conversations. Preserve the original
        // activity start across appends when the provider supplies no start time.
        let key = SessionKey(agent: agent, sessionId: id, pid: agent == .codex ? 0 : pid)
        let signal = max(evidence, checked.flatMap { $0 <= now ? $0 : nil } ?? evidence)
        return (ActivityEvent(session: key, activity: state, at: signal, project: cwd, since: since), evidence)
    }
}
