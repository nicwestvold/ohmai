import Foundation

/// What was last seen of one session, for display. Kept apart from leases: a lease is a claim
/// to stay awake and expires on purpose; a row says what the session is doing.
public struct SessionRow: Sendable, Equatable {
    /// What the session was last seen doing.
    public enum Observed: Sendable, Equatable {
        case working
        /// Waiting on the user (an approval or a question).
        case waiting
        /// The turn finished; the session waits for the next prompt.
        case idle
        /// Busy, but no sign of work past the quiet limit. ohmai isn't sure.
        case quiet
    }

    /// How far the row can be trusted.
    public enum Condition: Sendable, Equatable {
        /// A source reports it now.
        case current
        /// The source was lost or could only partly check. `observed` is the last known state.
        case unconfirmed
        case ended(EndReason)
    }

    public enum EndReason: Sendable, Equatable {
        case exited
        /// No longer in a complete report, for no known reason.
        case notObserved
    }

    /// A state the session was in before, so a glance can say what changed while you were away.
    public struct Transition: Sendable, Equatable {
        public let observed: Observed
        public let since: Date
        public let until: Date
    }

    /// Earlier states kept per row: enough for an afternoon, never a log.
    public static let historyLimit = 8

    public let key: SessionKey
    public internal(set) var observed: Observed
    /// When `observed` began.
    public internal(set) var since: Date
    public internal(set) var condition: Condition
    /// When `condition` began.
    public internal(set) var conditionSince: Date
    public internal(set) var lastObservedAt: Date
    /// The source's own last write, when it has one.
    public internal(set) var lastEvidenceAt: Date?
    public internal(set) var project: String?
    /// Rows no source will report again are kept until then, then dropped.
    public internal(set) var heldUntil: Date?
    /// Earlier states, oldest first, at most `historyLimit`. In memory only.
    public internal(set) var history: [Transition] = []

    /// Moves to a new state, keeping the one it leaves in `history`.
    mutating func change(to observed: Observed, since: Date) {
        let until = max(self.since, since)
        if until > self.since {
            history.append(Transition(observed: self.observed, since: self.since, until: until))
            if history.count > Self.historyLimit { history.removeFirst(history.count - Self.historyLimit) }
        }
        self.observed = observed
        self.since = since
    }

    public var isCurrent: Bool { condition == .current }
    public var hasEnded: Bool {
        if case .ended = condition { return true }
        return false
    }
    public var needsUser: Bool { condition == .current && observed == .waiting }
}

/// One reading from a source.
public struct SessionObservation: Sendable, Equatable {
    public let key: SessionKey
    public let observed: SessionRow.Observed
    public let at: Date
    /// When the session entered this state, per the agent's own records. Nil if unknown.
    public let since: Date?
    public let evidence: Date?
    public let project: String?
    /// For a reading the source won't refresh: drop the row then unless seen again.
    public let until: Date?

    public init(
        key: SessionKey, observed: SessionRow.Observed, at: Date, since: Date? = nil,
        evidence: Date? = nil, project: String? = nil, until: Date? = nil
    ) {
        self.until = until
        self.key = key
        self.observed = observed
        self.at = at
        self.since = since
        self.evidence = evidence
        self.project = project
    }
}

/// Every session ohmai has seen recently, and what it was last seen doing. A pure value type:
/// feed it observations and a clock. In memory only.
///
/// Power never depends on it. It can't keep the Mac awake; it only decides what the menu shows.
/// Every row it can no longer confirm is held for `retention`, then dropped, so it stays bounded.
public struct SessionRegistry: Sendable, Equatable {
    /// How long an ended or unconfirmed row stays visible.
    public static let retention: TimeInterval = 15 * 60
    public static let maxEnded = 32
    public static let maxRows = 512

    public private(set) var rowsByKey: [SessionKey: SessionRow] = [:]
    private var batching = false

    public init() {}

    /// Needs you first, then working, quiet, done, unconfirmed and ended. Within a group,
    /// the longest-running first.
    public var rows: [SessionRow] {
        rowsByKey.values.sorted {
            (Self.rank($0), $0.since, $0.key.sessionId, $0.key.pid) < (Self.rank($1), $1.since, $1.key.sessionId, $1.key.pid)
        }
    }

    /// The earliest time a row will be dropped, for scheduling a refresh.
    public var nextDeadline: Date? {
        rowsByKey.values.lazy.compactMap(\.heldUntil).min()
    }

    /// Reconcile all providers before evicting rows. A full snapshot can replace
    /// hundreds of sessions in one update on the main actor.
    package mutating func withBatch(_ update: (inout Self) -> Void) {
        let wasBatching = batching
        batching = true
        update(&self)
        batching = wasBatching
        enforceBounds()
    }

    /// Records a reading. Timestamps in the future are clamped to `now`. A reading older than
    /// the row's last one is ignored. A repeated state keeps its original start; the agent's
    /// own start time only ever moves it earlier.
    public mutating func observe(_ observation: SessionObservation, now: Date) {
        let at = min(observation.at, now)
        let evidence = observation.evidence.map { min($0, at) }
        let since = min(observation.since ?? at, at)
        let key = observation.key

        guard var row = rowsByKey[key], !Self.isEnded(row) else {
            // A reading from before the end can't bring a session back.
            if let ended = rowsByKey[key], at < ended.conditionSince { return }
            replaceConversations(of: key)
            rowsByKey[key] = SessionRow(
                key: key, observed: observation.observed, since: since, condition: .current,
                conditionSince: at, lastObservedAt: at, lastEvidenceAt: evidence,
                project: observation.project, heldUntil: observation.until)
            enforceBounds()
            return
        }
        guard at >= row.lastObservedAt else { return }
        if row.observed == observation.observed {
            row.since = min(row.since, since)
        } else {
            row.change(to: observation.observed, since: since)
        }
        if row.condition != .current {
            row.condition = .current
            row.conditionSince = at
        }
        row.lastObservedAt = at
        row.lastEvidenceAt = [row.lastEvidenceAt, evidence].compactMap { $0 }.max()
        if let project = observation.project { row.project = project }
        row.heldUntil = observation.until
        rowsByKey[key] = row
    }

    /// An adapter scan can deliver active and departing sessions together.
    public mutating func apply(_ events: [ActivityEvent], now: Date) {
        withBatch { registry in
            for event in events { registry.apply(event, now: now) }
        }
    }

    /// Applies an adapter event (the Swift fallback path).
    public mutating func apply(_ event: ActivityEvent, now: Date) {
        let observed: SessionRow.Observed
        switch event.activity {
        case .busy: observed = .working
        case .waiting: observed = .waiting
        case .idle: observed = .idle
        case .gone:
            switch event.reason {
            case .exited: end(event.session, reason: .exited, now: now)
            case .quiet: hold(event.session, as: .quiet, now: now)
            case .finished: hold(event.session, as: .idle, now: now)
            case .unrecognized: unconfirm(event.session, now: now)
            case nil: end(event.session, reason: .notObserved, now: now)
            }
            return
        }
        observe(SessionObservation(
            key: event.session, observed: observed, at: event.at, since: event.since, project: event.project), now: now)
    }

    /// A session that is over. One that had finished its turn just leaves: nothing was lost.
    /// Any other stays visible as ended for `retention`.
    public mutating func end(_ key: SessionKey, reason: SessionRow.EndReason, now: Date) {
        guard var row = rowsByKey[key], !Self.isEnded(row) else { return }
        guard row.observed != .idle else {
            rowsByKey[key] = nil
            return
        }
        row.condition = .ended(reason)
        row.conditionSince = now
        row.heldUntil = now.addingTimeInterval(Self.retention)
        rowsByKey[key] = row
        enforceBounds()
    }

    /// The source can't vouch for this row now. It keeps its last known state, marked, and
    /// is never turned into ended from here: only a complete report can say a session ended.
    public mutating func unconfirm(_ key: SessionKey, now: Date) {
        guard var row = rowsByKey[key], row.condition == .current else { return }
        row.condition = .unconfirmed
        row.conditionSince = now
        row.heldUntil = now.addingTimeInterval(Self.retention)
        rowsByKey[key] = row
    }

    public mutating func unconfirm(agents: Set<Agent>, now: Date) {
        for key in rowsByKey.keys where agents.contains(key.agent) { unconfirm(key, now: now) }
    }

    /// A complete report for `agent`: any row it no longer lists has ended.
    public mutating func reconcile(
        agent: Agent, present: Set<SessionKey>, reason: SessionRow.EndReason, now: Date
    ) {
        for key in rowsByKey.keys where key.agent == agent && !present.contains(key) {
            end(key, reason: reason, now: now)
        }
    }

    /// Claude's `/clear` and `/resume`, and pi's `/new`, `/resume` and `/fork`, start another
    /// conversation in the same process. One status file per process means one conversation
    /// per process at a time, so the old row was replaced, not exited. A row that already
    /// ended stays: its process was gone, and a new one reusing the pid is someone else.
    /// Codex keys carry no pid.
    private mutating func replaceConversations(of key: SessionKey) {
        guard key.pid > 0 else { return }
        for (other, row) in rowsByKey
        where other.agent == key.agent && other.pid == key.pid && other.sessionId != key.sessionId && !row.hasEnded {
            rowsByKey[other] = nil
        }
    }

    /// Removes rows past their hold.
    public mutating func prune(now: Date) {
        guard let deadline = nextDeadline, deadline <= now else { return }
        rowsByKey = rowsByKey.filter { _, row in row.heldUntil.map { now < $0 } ?? true }
    }

    /// A state the source reports once and won't repeat (the Swift adapters' quiet limit,
    /// Codex's finished turn). Shown, then dropped after `retention` unless seen again.
    private mutating func hold(_ key: SessionKey, as observed: SessionRow.Observed, now: Date) {
        guard var row = rowsByKey[key], !Self.isEnded(row) else { return }
        if row.observed != observed {
            row.change(to: observed, since: observed == .quiet ? (row.lastEvidenceAt ?? row.lastObservedAt) : now)
        }
        row.condition = .current
        row.conditionSince = now
        row.heldUntil = now.addingTimeInterval(Self.retention)
        rowsByKey[key] = row
    }

    /// Evict held rows first. For live rows keep higher menu priorities, breaking
    /// ties deterministically so repeated snapshots keep the same sessions.
    private mutating func enforceBounds() {
        guard !batching, rowsByKey.count > Self.maxEnded else { return }
        let ended = rowsByKey.values.filter(Self.isEnded)
        if ended.count > Self.maxEnded {
            let oldest = ended.sorted {
                if $0.conditionSince != $1.conditionSince { return $0.conditionSince < $1.conditionSince }
                return Self.keyPrecedes($0.key, $1.key)
            }
            for row in oldest.prefix(ended.count - Self.maxEnded) {
                rowsByKey[row.key] = nil
            }
        }
        guard rowsByKey.count > Self.maxRows else { return }
        let victims = rowsByKey.values.sorted {
            if ($0.heldUntil == nil) != ($1.heldUntil == nil) { return $0.heldUntil != nil }
            if Self.rank($0) != Self.rank($1) { return Self.rank($0) > Self.rank($1) }
            if $0.lastObservedAt != $1.lastObservedAt { return $0.lastObservedAt < $1.lastObservedAt }
            return Self.keyPrecedes($0.key, $1.key)
        }
        for row in victims.prefix(rowsByKey.count - Self.maxRows) { rowsByKey[row.key] = nil }
    }

    private static func keyPrecedes(_ lhs: SessionKey, _ rhs: SessionKey) -> Bool {
        (lhs.sessionId, lhs.pid, lhs.agent.rawValue) < (rhs.sessionId, rhs.pid, rhs.agent.rawValue)
    }

    private static func isEnded(_ row: SessionRow) -> Bool { row.hasEnded }

    private static func rank(_ row: SessionRow) -> Int {
        switch row.condition {
        case .ended: return 5
        case .unconfirmed: return 4
        case .current:
            switch row.observed {
            case .waiting: return 0
            case .working: return 1
            case .quiet: return 2
            case .idle: return 3
            }
        }
    }
}
