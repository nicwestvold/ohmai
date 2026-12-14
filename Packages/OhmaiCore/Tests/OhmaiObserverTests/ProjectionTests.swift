#if DEBUG
import Foundation
import Testing
import OhmaiCore
@testable import OhmaiObserver

@Suite("Synthetic menu preview")
struct ProjectionTests {
    private let now = Date(timeIntervalSince1970: 10000)
    private func preview(
        _ provider: Agent = .claude, state: String = "working", turn: String = "unknown",
        pid: Int32? = 1, liveness: String = "alive", coverage: String = "complete",
        since: Int64? = 9_990_000, evidence: Int64? = 9_999_000
    ) -> LeaseBook {
        let row = WatchSnapshot.Session(
            id: "demo", pid: pid, activity: state, turn: turn, liveness: liveness,
            activity_since_ms: since, last_evidence_at_ms: evidence)
        let report = WatchSnapshot.Report(provider: provider.rawValue, coverage: coverage, sessions: [row])
        return WatchSnapshot(version: 1, mode: "live", reports: [report]).preview(now: now, prefs: .default)
    }

    @Test func requiresFreshProcessEvidenceAndCompleteCoverage() {
        #expect(preview().leases.count == 1)
        #expect(preview(coverage: "partial").leases.isEmpty)
        #expect(preview(coverage: "unavailable").leases.isEmpty)
        #expect(preview(pid: nil).leases.isEmpty)
        #expect(preview(liveness: "unknown").leases.isEmpty)
        #expect(preview(liveness: "exited").leases.isEmpty)
        #expect(preview(state: "idle").leases.isEmpty)
        #expect(preview(state: "unrecognized").leases.isEmpty)
        #expect(preview(evidence: nil).leases.isEmpty)
        #expect(preview(evidence: 10_010_000).leases.isEmpty)
        #expect(preview(evidence: 1_000_000).leases.isEmpty)
    }

    @Test func doesNotRenewOldEvidenceOrResetAWait() {
        #expect(preview(evidence: 9_400_000).leases.isEmpty)
        #expect(preview(.pi, state: "waiting", since: 1_000_000).leases.isEmpty)
        let lease = preview(.pi, state: "waiting").leases.first
        #expect(lease?.lastSignalAt == now.addingTimeInterval(-1))
        #expect(lease?.activitySince == now.addingTimeInterval(-10))
    }

    @Test func codexRequiresAnOpenTurnAndALiveWriter() {
        #expect(preview(.codex, state: "unknown", turn: "open").leases.first?.isBusy == true)
        #expect(preview(.codex, state: "unknown", turn: "open", liveness: "unknown").leases.isEmpty)
        for turn in ["completed", "interrupted", "unknown"] {
            #expect(preview(.codex, state: "unknown", turn: turn).leases.isEmpty)
        }
    }
}
#endif
