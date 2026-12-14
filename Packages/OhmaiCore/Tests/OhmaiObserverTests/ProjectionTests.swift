import Foundation
import Testing
import OhmaiCore
@testable import OhmaiObserver

@Suite("Live menu projection")
struct ProjectionTests {
    private let now = Date(timeIntervalSince1970: 10000)
    private func snapshot(
        _ provider: Agent = .claude, state: String = "working", turn: String = "unknown",
        pid: Int32? = 1, liveness: String = "alive", coverage: String = "complete",
        since: Int64? = 9_990_000, evidence: Int64? = 9_999_000
    ) -> WatchSnapshot {
        let row = WatchSnapshot.Session(
            id: "demo", pid: pid, activity: state, turn: turn, liveness: liveness,
            cwd: "/demo", activity_since_ms: since, last_evidence_at_ms: evidence)
        let report = WatchSnapshot.Report(provider: provider.rawValue, coverage: coverage, sessions: [row])
        return WatchSnapshot(version: 1, mode: "live", reports: [report])
    }

    private func preview(_ input: WatchSnapshot) -> LeaseBook {
        var book = LeaseBook()
        _ = input.apply(to: &book, swiftProviders: [], now: now, prefs: .default)
        return book
    }

    @Test func requiresFreshProcessEvidenceAndCompleteCoverage() {
        #expect(preview(snapshot()).leases.count == 1)
        #expect(preview(snapshot(coverage: "partial")).leases.isEmpty)
        #expect(preview(snapshot(coverage: "unavailable")).leases.isEmpty)
        #expect(preview(snapshot(pid: nil)).leases.isEmpty)
        #expect(preview(snapshot(liveness: "unknown")).leases.isEmpty)
        #expect(preview(snapshot(liveness: "exited")).leases.isEmpty)
        #expect(preview(snapshot(state: "idle")).leases.isEmpty)
        #expect(preview(snapshot(state: "unrecognized")).leases.isEmpty)
        #expect(preview(snapshot(evidence: nil)).leases.isEmpty)
        #expect(preview(snapshot(evidence: 10_010_000)).leases.isEmpty)
        #expect(preview(snapshot(evidence: 1_000_000)).leases.isEmpty)
    }

    @Test func doesNotRenewOldEvidenceOrResetAWait() {
        #expect(preview(snapshot(evidence: 9_400_000)).leases.isEmpty)
        #expect(preview(snapshot(.pi, state: "waiting", since: 1_000_000)).leases.isEmpty)
        let lease = preview(snapshot(.pi, state: "waiting")).leases.first
        #expect(lease?.project == "/demo")
        #expect(lease?.lastSignalAt == now.addingTimeInterval(-1))
        #expect(lease?.activitySince == now.addingTimeInterval(-10))
    }

    @Test func codexRequiresAnOpenTurnAndALiveWriter() {
        #expect(preview(snapshot(.codex, state: "unknown", turn: "open")).leases.first?.isBusy == true)
        #expect(preview(snapshot(.codex, state: "unknown", turn: "open", liveness: "unknown")).leases.isEmpty)
        for turn in ["completed", "interrupted", "unknown"] {
            #expect(preview(snapshot(.codex, state: "unknown", turn: turn)).leases.isEmpty)
        }
    }

    @Test func expiresIntoIndependentScanAndReturnsToRust() {
        var book = LeaseBook()
        let wait = snapshot(.pi, state: "waiting")
        #expect(wait.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
        let later = now.addingTimeInterval(600)
        let fallback = wait.apply(to: &book, swiftProviders: [], now: later, prefs: .default)
        #expect(fallback == [.pi])
        #expect(book.leases.isEmpty)
        let key = SessionKey(agent: .pi, sessionId: "demo", pid: 1)
        book.apply(ActivityEvent(session: key, activity: .waiting, at: later, since: now), now: later)
        let incomplete = snapshot(.pi, coverage: "partial")
        #expect(incomplete.apply(to: &book, swiftProviders: fallback, now: later, prefs: .default) == [.pi])
        #expect(book.leases.first?.lastSignalAt == later)
        let idle = snapshot(.pi, state: "idle")
        #expect(idle.apply(to: &book, swiftProviders: fallback, now: later, prefs: .default).isEmpty)
        #expect(book.leases.isEmpty)
    }

    @Test func appendsKeepTheStartAndMissingRowsRelease() {
        var book = LeaseBook()
        for time: Int64 in [9_980_000, 9_999_000] {
            let open = snapshot(.codex, state: "unknown", turn: "open", since: nil, evidence: time)
            #expect(open.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
        }
        #expect(book.leases.first?.activitySince == now.addingTimeInterval(-20))
        #expect(book.leases.first?.lastSignalAt == now.addingTimeInterval(-1))
        let absent = snapshot(.codex, coverage: "absent")
        #expect(absent.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
        #expect(book.leases.isEmpty)
    }
}
