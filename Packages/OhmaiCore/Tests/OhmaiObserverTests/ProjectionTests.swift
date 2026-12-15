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

    /// An approval prompt reported by Codex's app-server (`--codex-server`) is a wait, capped like one.
    @Test func codexWaitingOnApprovalIsAWait() {
        let lease = preview(snapshot(.codex, state: "waiting", turn: "open")).leases.first
        #expect(lease?.kind == .waiting(since: Date(timeIntervalSince1970: 9990)))
    }

    @Test func replacedStatusWithOlderEvidenceWithdrawsPreviousClaim() {
        var book = LeaseBook()
        let busy = snapshot()
        #expect(busy.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
        #expect(book.leases.count == 1)
        var replacement = snapshot(since: 1_000_000, evidence: 1_000_000)
        replacement.checked_at_ms = 9_950_000
        #expect(replacement.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
        #expect(book.leases.isEmpty)
    }

    @Test func rechecksKeepLongSessionsWithRustAndRespectBothLimits() {
        for state in ["waiting", "working"] {
            var book = LeaseBook()
            var input = snapshot(.pi, state: state, since: 8_000_000, evidence: 8_000_000)
            input.checked_at_ms = 10_000_000
            #expect(input.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
            #expect(book.leases.first?.lastSignalAt == now)
            #expect(book.leases.first?.activitySince == now.addingTimeInterval(-2000))
            let later = now.addingTimeInterval(600)
            #expect(input.apply(to: &book, swiftProviders: [], now: later, prefs: .default).isEmpty)
            #expect(book.leases.isEmpty)
            input.checked_at_ms = 11_590_000
            #expect(input.apply(to: &book, swiftProviders: [], now: now.addingTimeInterval(1590), prefs: .default).isEmpty)
            #expect(book.nextExpiry(prefs: .default) == now.addingTimeInterval(1600))
            input.checked_at_ms = 11_610_000
            #expect(input.apply(to: &book, swiftProviders: [], now: now.addingTimeInterval(1610), prefs: .default).isEmpty)
            #expect(book.leases.isEmpty)
        }
    }

    @Test func checksNeverReviveUnverifiedRows() {
        for var input in [snapshot(liveness: "unknown"), snapshot(pid: nil), snapshot(evidence: nil),
                          snapshot(.codex, state: "unknown", turn: "completed"), snapshot(state: "waiting", since: nil)] {
            input.checked_at_ms = 10_000_000
            #expect(preview(input).leases.isEmpty)
        }
        var future = snapshot(since: 8_000_000, evidence: 8_000_000)
        future.checked_at_ms = 10_005_000
        #expect(preview(future).leases.isEmpty)
    }

    @Test func piProofOfLifeIsScopedToTheRightSessionAndCheck() throws {
        let home = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: home) }
        let folder = home.appending(path: "Library/Application Support/ohmai/pi")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let transcript = home.appending(path: "demo.jsonl")
        try Data().write(to: transcript)
        let status = folder.appending(path: "1.json")
        func writeStatus(_ id: String) throws {
            let data = try JSONSerialization.data(withJSONObject: [
                "pid": 1, "sessionId": id, "status": "busy", "sessionFile": transcript.path
            ])
            try data.write(to: status)
        }
        try writeStatus("another-session")
        var input = snapshot(.pi, since: 1_000_000, evidence: 1_000_000)
        let stamp = Int64(Date.now.timeIntervalSince1970 * 1000)
        input.checked_at_ms = stamp - 1000
        var writes = TranscriptWrites(home: home)
        #expect(writes.supplement(input).reports[0].sessions[0].last_evidence_at_ms == 1_000_000)
        try writeStatus("demo")
        #expect(writes.supplement(input).reports[0].sessions[0].last_evidence_at_ms == 1_000_000)
        input.checked_at_ms = stamp
        let fresh = writes.supplement(input)
        #expect(fresh.reports[0].sessions[0].last_evidence_at_ms != 1_000_000)
        #expect(fresh.reports[0].sessions[0].activity_since_ms == 1_000_000)
    }

    /// Within one process check, a later status rewrite with older evidence must not
    /// inherit the earlier reading. Only transcript times may be cached.
    @Test func olderStatusEvidenceIsNotReplacedByACachedReading() {
        let home = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        var writes = TranscriptWrites(home: home)
        let checked = Int64(Date.now.timeIntervalSince1970 * 1000)
        var recent = snapshot(.claude, since: checked - 5000, evidence: checked - 5000)
        recent.checked_at_ms = checked
        #expect(writes.supplement(recent).reports[0].sessions[0].last_evidence_at_ms == checked - 5000)
        let old = checked - 7_200_000
        var quiet = snapshot(.claude, since: old, evidence: old)
        quiet.checked_at_ms = checked
        let result = writes.supplement(quiet)
        #expect(result.reports[0].sessions[0].last_evidence_at_ms == old)
        var book = LeaseBook()
        _ = result.apply(to: &book, swiftProviders: [], now: Date(timeIntervalSince1970: Double(checked) / 1000),
                         prefs: .default)
        #expect(book.leases.isEmpty)
    }

    @Test func incompleteCoverageAloneHandsOffAndReturnsToRust() {
        var book = LeaseBook()
        let wait = snapshot(.pi, state: "waiting")
        #expect(wait.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
        let later = now.addingTimeInterval(600)
        let incomplete = snapshot(.pi, coverage: "partial")
        let fallback = incomplete.apply(to: &book, swiftProviders: [], now: later, prefs: .default)
        #expect(fallback == [.pi])
        #expect(book.leases.isEmpty)
        let key = SessionKey(agent: .pi, sessionId: "demo", pid: 1)
        book.apply(ActivityEvent(session: key, activity: .waiting, at: later, since: now), now: later)
        #expect(incomplete.apply(to: &book, swiftProviders: fallback, now: later, prefs: .default) == [.pi])
        #expect(book.leases.first?.lastSignalAt == later)
        let idle = snapshot(.pi, state: "idle")
        #expect(idle.apply(to: &book, swiftProviders: fallback, now: later, prefs: .default).isEmpty)
        #expect(book.leases.isEmpty)
    }

    @Test func appendsKeepTheStartAndMissingRowsRelease() {
        var book = LeaseBook()
        for time: Int64 in [9_980_000, 9_999_000] {
            var open = snapshot(.codex, state: "unknown", turn: "open", since: nil, evidence: time)
            open.checked_at_ms = 9_998_000
            #expect(open.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
        }
        #expect(book.leases.first?.activitySince == now.addingTimeInterval(-20))
        #expect(book.leases.first?.lastSignalAt == now.addingTimeInterval(-1))
        let absent = snapshot(.codex, coverage: "absent")
        #expect(absent.apply(to: &book, swiftProviders: [], now: now, prefs: .default).isEmpty)
        #expect(book.leases.isEmpty)
    }
}
