import Foundation
import OhmaiCore

extension WatchSnapshot {
    /// Each provider has one owner. A partial scan or a signal past its timeout
    /// needs an independent Swift scan, never a renewal from a heartbeat.
    public func apply(
        to book: inout LeaseBook, swiftProviders: Set<Agent>, now: Date, prefs: Prefs
    ) -> Set<Agent> {
        var fallback = Set<Agent>()
        var events = [ActivityEvent]()
        for report in reports {
            guard let agent = Agent(rawValue: report.provider) else { continue }
            if report.coverage == "partial" || report.coverage == "unavailable" {
                fallback.insert(agent)
                continue
            }
            guard report.coverage == "complete" else { continue }
            for row in report.sessions {
                guard let event = row.event(for: agent, now: now) else { continue }
                let age = now.timeIntervalSince(event.at)
                if event.activity == .waiting, let since = event.since,
                   now.timeIntervalSince(since) >= prefs.waitingCap { continue }
                if agent == .codex && age >= prefs.busyQuietLimit { continue }
                if age >= prefs.signalTimeout || (event.activity == .busy && age >= prefs.busyQuietLimit) {
                    // Status flags may stay unchanged while the transcript is still growing.
                    fallback.insert(agent)
                    break
                }
                events.append(event)
            }
        }

        // Withdraw vanished sessions and clear ownership transitions. A newly
        // started Swift adapter must establish its own evidence from disk.
        let retained = swiftProviders.intersection(fallback)
        let present = Set(events.lazy.map(\.session))
        for key in book.leasesBySession.keys where !retained.contains(key.agent) {
            if fallback.contains(key.agent) || swiftProviders.contains(key.agent) || !present.contains(key) {
                book.apply(ActivityEvent(session: key, activity: .gone, at: now), now: now)
            }
        }
        for event in events where !fallback.contains(event.session.agent) {
            book.apply(event, now: now)
        }
        book.prune(at: now, prefs: prefs)
        return fallback
    }
}

private extension WatchSnapshot.Session {
    func event(for agent: Agent, now: Date) -> ActivityEvent? {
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
        return ActivityEvent(session: key, activity: state, at: evidence, project: cwd, since: since)
    }
}
