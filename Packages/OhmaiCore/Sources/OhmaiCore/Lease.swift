import Foundation

/// A time-boxed claim to stay awake, renewed by signals from a busy or waiting session.
///
/// Every lease expires: a busy lease when signals stop for `Prefs.signalTimeout`, a waiting
/// lease at the earlier of that and `Prefs.waitingCap` after waiting started.
/// Pid liveness and start-time checks are layered on by the session registry (build step 3).
public struct Lease: Sendable, Equatable {
    public enum Kind: Sendable, Equatable {
        case busy
        case waiting(since: Date)
    }

    public let session: SessionKey
    public var kind: Kind
    public let grantedAt: Date
    public var lastSignalAt: Date
    /// Source evidence stays distinct from a successful process recheck.
    public var lastEvidenceAt: Date?
    public var project: String?
    /// When the session entered its current activity. For display ("busy · 9m").
    public var activitySince: Date

    public init(
        session: SessionKey, kind: Kind, grantedAt: Date, lastSignalAt: Date,
        project: String? = nil, activitySince: Date? = nil, lastEvidenceAt: Date? = nil
    ) {
        self.session = session
        self.kind = kind
        self.grantedAt = grantedAt
        self.lastSignalAt = lastSignalAt
        self.lastEvidenceAt = lastEvidenceAt
        self.project = project
        self.activitySince = activitySince ?? grantedAt
    }

    public var isBusy: Bool { kind == .busy }

    public func expiresAt(prefs: Prefs) -> Date {
        let signalExpiry = lastSignalAt.addingTimeInterval(prefs.signalTimeout)
        switch kind {
        case .busy:
            guard let lastEvidenceAt else { return signalExpiry }
            return min(signalExpiry, lastEvidenceAt.addingTimeInterval(prefs.busyQuietLimit))
        case .waiting(let since):
            return min(signalExpiry, since.addingTimeInterval(prefs.waitingCap))
        }
    }

    public func isActive(at now: Date, prefs: Prefs) -> Bool {
        now < expiresAt(prefs: prefs)
    }
}

/// The set of current leases, keyed by session. A pure value type: feed it events and a clock.
public struct LeaseBook: Sendable, Equatable {
    public private(set) var leasesBySession: [SessionKey: Lease] = [:]

    public init() {}

    /// Leases in a stable order (oldest grant first).
    public var leases: [Lease] {
        leasesBySession.values.sorted {
            ($0.grantedAt, $0.session.sessionId) < ($1.grantedAt, $1.session.sessionId)
        }
    }

    /// Applies an event. Timestamps in the future are clamped to `now`, so a skewed clock
    /// can't stretch a lease. `idle` and `gone` always release, even if out of order:
    /// when in doubt, release.
    ///
    /// The agent-reported `since` is clamped to `at` and only ever moves the waiting cap's
    /// start *earlier*, so it can shorten a waiting lease but never extend one.
    ///
    /// `lastEvidenceAt` is the source's own last write, kept apart from a process recheck
    /// that renews `at`. A busy lease never outlives the quiet limit measured from it.
    /// It is clamped to `at` too, so a skewed source can't push the quiet limit out.
    public mutating func apply(_ event: ActivityEvent, now: Date, lastEvidenceAt: Date? = nil) {
        let at = min(event.at, now)
        let lastEvidenceAt = lastEvidenceAt.map { min($0, at) }
        let since = min(event.since ?? lastEvidenceAt ?? at, at)
        let key = event.session

        switch event.activity {
        case .idle, .gone:
            leasesBySession[key] = nil

        case .busy, .waiting:
            guard var lease = leasesBySession[key] else {
                let kind: Lease.Kind = event.activity == .busy ? .busy : .waiting(since: since)
                leasesBySession[key] = Lease(
                    session: key, kind: kind, grantedAt: at, lastSignalAt: at,
                    project: event.project, activitySince: since, lastEvidenceAt: lastEvidenceAt)
                return
            }
            // Ignore stale, out-of-order signals.
            guard at >= lease.lastSignalAt else { return }
            lease.lastSignalAt = at
            lease.lastEvidenceAt = lastEvidenceAt
            if let project = event.project { lease.project = project }
            switch (lease.kind, event.activity) {
            case (.waiting(let started), .waiting):
                // The cap counts from when waiting started: keep the earliest known start.
                let first = min(started, since)
                lease.kind = .waiting(since: first)
                lease.activitySince = first
            case (_, .waiting):
                lease.kind = .waiting(since: since)
                lease.activitySince = since
            case (.busy, .busy):
                if event.since != nil { lease.activitySince = since }
            default:
                lease.kind = .busy
                lease.activitySince = since
            }
            leasesBySession[key] = lease
        }
    }

    /// When the earliest lease expires, or nil if there are none. The app sleeps until then
    /// instead of polling.
    public func nextExpiry(prefs: Prefs) -> Date? {
        leasesBySession.values.map { $0.expiresAt(prefs: prefs) }.min()
    }

    /// Removes expired leases and returns them.
    @discardableResult
    public mutating func prune(at now: Date, prefs: Prefs) -> [Lease] {
        let expired = leasesBySession.values.filter { !$0.isActive(at: now, prefs: prefs) }
        for lease in expired { leasesBySession[lease.session] = nil }
        return expired
    }
}
