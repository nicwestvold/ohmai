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
        case (.claude, "waiting", _), (.pi, "waiting", _), (.codex, "waiting", _):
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

extension WatchSnapshot {
    /// Feeds the display registry. Unlike leases, every session in a complete report counts,
    /// including finished turns. A report that is not complete can't say a session ended:
    /// its rows keep their last known state, unconfirmed.
    ///
    /// Codex keeps a loaded conversation's rollout open. A finished turn whose rollout is
    /// still held is a session waiting for its next prompt, shown as idle for as long as it
    /// stays open; one no process holds was closed. Without that evidence (the writer check
    /// was cut short), a finished turn is shown only for a session this app run already
    /// tracks, and only within the quiet limit: Codex keeps a day of rollouts, and old ones
    /// aren't news.
    ///
    /// Rows of a provider a Swift adapter has taken over are left to that adapter.
    public func apply(
        to registry: inout SessionRegistry, swiftProviders: Set<Agent> = [], now: Date, quietLimit: TimeInterval
    ) {
        registry.withBatch {
            projectRows(into: &$0, swiftProviders: swiftProviders, now: now, quietLimit: quietLimit)
        }
    }

    private func projectRows(
        into registry: inout SessionRegistry, swiftProviders: Set<Agent>, now: Date, quietLimit: TimeInterval
    ) {
        for report in reports {
            guard let agent = Agent(rawValue: report.provider) else { continue }
            guard report.coverage == "complete" else {
                if !swiftProviders.contains(agent) { registry.unconfirm(agents: [agent], now: now) }
                continue
            }
            var present = Set<SessionKey>()
            for row in report.sessions {
                switch row.reading(for: agent, now: now, quietLimit: quietLimit) {
                case .observe(let observation):
                    registry.observe(observation, now: now)
                    present.insert(observation.key)
                case .finished(let key, let evidence):
                    guard let previous = registry.rowsByKey[key] else { continue }
                    // The expiry timer replays the latest snapshot. Missing or skewed
                    // timestamps must never move the first observed finish forward.
                    let firstFinish = previous.observed == .idle ? previous.since : now
                    let finish = min(evidence ?? now, firstFinish)
                    registry.observe(SessionObservation(
                        key: key, observed: .idle, at: now, since: finish, evidence: evidence,
                        project: row.cwd, until: finish.addingTimeInterval(quietLimit)), now: now)
                    present.insert(key)
                case .unconfirm(let key):
                    registry.unconfirm(key, now: now)
                    present.insert(key)
                case .exited(let key):
                    registry.end(key, reason: .exited, now: now)
                case nil:
                    continue
                }
            }
            // Claude and pi omit a session once its process exits. Codex drops old rollouts.
            registry.reconcile(
                agent: agent, present: present, reason: agent == .codex ? .notObserved : .exited, now: now)
        }
        registry.prune(now: now)
    }
}

private enum Reading {
    case observe(SessionObservation)
    case finished(SessionKey, Date?)
    case unconfirm(SessionKey)
    /// The source confirmed the session is over.
    case exited(SessionKey)
}

private extension WatchSnapshot.Session {
    func reading(for agent: Agent, now: Date, quietLimit: TimeInterval) -> Reading? {
        let date = { (ms: Int64) in Date(timeIntervalSince1970: Double(ms) / 1000) }
        let evidence = last_evidence_at_ms.map(date).map { min($0, now) }
        let since = activity_since_ms.map(date)
        let stale = evidence.map { now.timeIntervalSince($0) > quietLimit } ?? false

        if agent == .codex {
            let key = SessionKey(agent: .codex, sessionId: id, pid: 0)
            if liveness == "exited" { return .exited(key) }
            // An approval or question, from Codex's own app-server (`--codex-server`).
            if activity == "waiting", liveness == "alive", turn == "open" || turn == "unknown" {
                return .observe(SessionObservation(
                    key: key, observed: .waiting, at: now, since: since ?? evidence, evidence: evidence, project: cwd))
            }
            switch turn {
            case "open" where liveness == "alive":
                return .observe(SessionObservation(
                    key: key, observed: stale ? .quiet : .working, at: now,
                    since: stale ? evidence : since, evidence: evidence, project: cwd))
            case "completed" where liveness == "alive" && activity == "idle",
                 "interrupted" where liveness == "alive" && activity == "idle":
                return .observe(SessionObservation(
                    key: key, observed: .idle, at: now, since: since ?? evidence, evidence: evidence, project: cwd))
            case "completed", "interrupted":
                return .finished(key, evidence)
            default:
                // The rollout is present, but its writer or turn state is unknown.
                return .unconfirm(key)
            }
        }

        guard let pid, pid > 0 else { return nil }
        let key = SessionKey(agent: agent, sessionId: id, pid: pid)
        // The process check failed this time. The status file alone can't confirm it.
        guard liveness == "alive" else { return .unconfirm(key) }
        let observed: SessionRow.Observed
        var start = since
        switch activity {
        case "working":
            observed = stale ? .quiet : .working
            if stale { start = evidence }
        case "waiting": observed = .waiting
        case "idle": observed = .idle
        default: return .unconfirm(key)
        }
        return .observe(SessionObservation(
            key: key, observed: observed, at: now, since: start, evidence: evidence, project: cwd,
            background: background ?? false))
    }
}
