import Foundation
import Testing
import OhmaiCore
@testable import OhmaiObserver

@Suite("Registry projection")
struct RegistryProjectionTests {
    private let now = Date(timeIntervalSince1970: 10000)
    private let quiet: TimeInterval = 3600

    private func row(
        _ id: String = "demo", state: String = "working", turn: String = "unknown", pid: Int32? = 1,
        liveness: String = "alive", since: Int64? = 9_990_000, evidence: Int64? = 9_999_000
    ) -> WatchSnapshot.Session {
        WatchSnapshot.Session(
            id: id, pid: pid, activity: state, turn: turn, liveness: liveness,
            cwd: "/demo", activity_since_ms: since, last_evidence_at_ms: evidence)
    }

    private func snapshot(_ rows: [WatchSnapshot.Session], _ provider: Agent = .claude, coverage: String = "complete") -> WatchSnapshot {
        WatchSnapshot(version: 1, mode: "live", reports: [
            WatchSnapshot.Report(provider: provider.rawValue, coverage: coverage, sessions: rows),
        ])
    }

    private func project(_ input: WatchSnapshot, into registry: inout SessionRegistry, at: Date? = nil) {
        input.apply(to: &registry, now: at ?? now, quietLimit: quiet)
    }

    private func claudeKey(_ id: String = "demo", pid: Int32 = 1) -> SessionKey {
        SessionKey(agent: .claude, sessionId: id, pid: pid)
    }

    @Test func everyLiveStateIsShownIncludingDone() {
        var registry = SessionRegistry()
        project(snapshot([
            row("w"), row("q", state: "waiting", pid: 2), row("i", state: "idle", pid: 3),
        ]), into: &registry)
        #expect(registry.rows.map(\.observed) == [.waiting, .working, .idle])
        #expect(registry.rows.allSatisfy { $0.project == "/demo" && $0.isCurrent })
        #expect(registry.rowsByKey[claudeKey("w")]?.since == now.addingTimeInterval(-10))
    }

    @Test func aWaitWithoutAStartIsStillShown() {
        var registry = SessionRegistry()
        project(snapshot([row(state: "waiting", since: nil)]), into: &registry)
        #expect(registry.rows.first?.needsUser == true)
    }

    @Test func busyPastTheQuietLimitIsQuiet() {
        var registry = SessionRegistry()
        project(snapshot([row(since: 1_000_000, evidence: 5_000_000)]), into: &registry)
        let row = registry.rows[0]
        #expect(row.observed == .quiet)
        #expect(row.since == Date(timeIntervalSince1970: 5000))
    }

    @Test func aMissingSessionInACompleteReportHasEnded() {
        var registry = SessionRegistry()
        project(snapshot([row()]), into: &registry)
        project(snapshot([]), into: &registry, at: now.addingTimeInterval(30))
        #expect(registry.rows.first?.condition == .ended(.exited))
    }

    @Test(arguments: ["partial", "unavailable", "absent"])
    func anIncompleteReportUnconfirmsAndNeverEnds(_ coverage: String) {
        var registry = SessionRegistry()
        project(snapshot([row()]), into: &registry)
        project(snapshot([], coverage: coverage), into: &registry, at: now.addingTimeInterval(30))
        #expect(registry.rows.first?.condition == .unconfirmed)
        #expect(registry.rows.first?.observed == .working)
    }

    @Test(arguments: ["unknown", "exited"])
    func aFailedProcessCheckUnconfirms(_ liveness: String) {
        var registry = SessionRegistry()
        project(snapshot([row()]), into: &registry)
        project(snapshot([row(liveness: liveness)]), into: &registry, at: now.addingTimeInterval(30))
        #expect(registry.rows.first?.condition == .unconfirmed)
        // And never creates a row on its own.
        var empty = SessionRegistry()
        project(snapshot([row(liveness: liveness)]), into: &empty)
        #expect(empty.rows.isEmpty)
    }

    @Test func anUnknownStatusUnconfirms() {
        var registry = SessionRegistry()
        project(snapshot([row()]), into: &registry)
        project(snapshot([row(state: "brand-new")]), into: &registry, at: now.addingTimeInterval(30))
        #expect(registry.rows.first?.condition == .unconfirmed)
    }

    @Test func rowsWithoutAPidAreIgnored() {
        var registry = SessionRegistry()
        project(snapshot([row(pid: nil), row(pid: 0)]), into: &registry)
        #expect(registry.rows.isEmpty)
    }

    @Test func codexDoneIsShownOnlyForASessionThisRunSawWorking() {
        let done = snapshot([row(state: "unknown", turn: "completed", pid: nil, liveness: "unknown")], .codex)
        var fresh = SessionRegistry()
        project(done, into: &fresh)
        #expect(fresh.rows.isEmpty, "yesterday's rollouts aren't news")

        var registry = SessionRegistry()
        project(snapshot([row(state: "unknown", turn: "open")], .codex), into: &registry)
        #expect(registry.rows.first?.observed == .working)
        #expect(registry.rows.first?.key.pid == 0)
        project(done, into: &registry, at: now.addingTimeInterval(30))
        #expect(registry.rows.first?.observed == .idle)
        #expect(registry.rows.first?.isCurrent == true)
        // It leaves at the quiet limit even if no snapshot arrives then.
        let deadline = Date(timeIntervalSince1970: 9999).addingTimeInterval(quiet)
        #expect(registry.nextDeadline == deadline)
        var untouched = registry
        untouched.prune(now: deadline)
        #expect(untouched.rows.isEmpty)

        // Past the quiet limit it drops out, and a finished session just leaves.
        project(done, into: &registry, at: now.addingTimeInterval(quiet + 60))
        #expect(registry.rows.isEmpty)
    }

    @Test(arguments: ["completed", "interrupted"], [nil, 20_000_000] as [Int64?])
    func codexExpiryDoesNotSlideOnReplay(_ turn: String, _ evidence: Int64?) {
        var registry = SessionRegistry()
        project(snapshot([row(state: "unknown", turn: "open")], .codex), into: &registry)
        let done = snapshot([row(state: "unknown", turn: turn, pid: nil, evidence: evidence)], .codex)
        let deadline = now.addingTimeInterval(quiet)
        for time in [now, deadline.addingTimeInterval(-1)] {
            project(done, into: &registry, at: time)
            #expect(registry.rows.first?.observed == .idle)
            #expect(registry.rows.first?.since == now)
            #expect(registry.nextDeadline == deadline)
        }
        project(done, into: &registry, at: deadline)
        #expect(registry.rows.isEmpty)
        project(done, into: &registry, at: deadline.addingTimeInterval(1))
        #expect(registry.rows.isEmpty)
    }

    @Test func newTurnGetsItsOwnExpiry() {
        var registry = SessionRegistry()
        let open = snapshot([row(state: "unknown", turn: "open")], .codex)
        let done = snapshot([row(state: "unknown", turn: "completed", evidence: nil)], .codex)
        for time in [now, now.addingTimeInterval(60)] {
            project(open, into: &registry, at: time)
            project(done, into: &registry, at: time)
            #expect(registry.nextDeadline == time.addingTimeInterval(quiet))
        }
    }

    @Test(arguments: ["unknown", "new-turn-state"])
    func unreadableCodexTurnReleasesWithoutEndingTheSession(_ turn: String) {
        var registry = SessionRegistry()
        var book = LeaseBook()
        for state in ["open", turn] {
            let input = snapshot([row(state: "unknown", turn: state)], .codex)
            project(input, into: &registry)
            _ = input.apply(to: &book, swiftProviders: [], now: now, prefs: .default)
            #expect(book.leases.count == (state == "open" ? 1 : 0))
        }
        #expect(registry.rows.first?.condition == .unconfirmed)
        #expect(registry.rows.first?.observed == .working)
        #expect(registry.nextDeadline == now.addingTimeInterval(SessionRegistry.retention))
    }

    @Test func codexWithoutAWriterThisTimeIsUnconfirmed() {
        var registry = SessionRegistry()
        project(snapshot([row(state: "unknown", turn: "open")], .codex), into: &registry)
        project(snapshot([row(state: "unknown", turn: "open", liveness: "unknown")], .codex), into: &registry,
                at: now.addingTimeInterval(5))
        #expect(registry.rows.first?.condition == .unconfirmed)
    }

    @Test func codexOpenPastTheQuietLimitIsQuietAndAVanishedRolloutEnds() {
        var registry = SessionRegistry()
        project(snapshot([row(state: "unknown", turn: "open", evidence: 5_000_000)], .codex), into: &registry)
        #expect(registry.rows.first?.observed == .quiet)
        project(snapshot([], .codex), into: &registry, at: now.addingTimeInterval(5))
        #expect(registry.rows.first?.condition == .ended(.notObserved))
    }

    @Test func anOpenCodexSessionWaitingForAPromptStaysIdle() throws {
        let idle = snapshot([row(state: "idle", turn: "completed", pid: nil, since: 9_000_000)], .codex)
        var registry = SessionRegistry()
        project(idle, into: &registry)
        // No need to have seen it working: its rollout is held, so the session is open.
        let shown = try #require(registry.rows.first)
        #expect(shown.observed == .idle)
        #expect(shown.since == Date(timeIntervalSince1970: 9000))
        #expect(shown.heldUntil == nil)
        // It stays past the quiet limit, for as long as it is held.
        project(idle, into: &registry, at: now.addingTimeInterval(quiet * 3))
        #expect(registry.rows.first?.observed == .idle)
        #expect(registry.rows.first?.isCurrent == true)
        // Closed after finishing: nothing was lost, so it just leaves.
        let closed = snapshot([row(state: "unknown", turn: "completed", pid: nil, liveness: "exited")], .codex)
        project(closed, into: &registry, at: now.addingTimeInterval(quiet * 3 + 5))
        #expect(registry.rows.isEmpty)
    }

    @Test func aCodexApprovalPromptNeedsYouThenWorkResumes() throws {
        var registry = SessionRegistry()
        project(snapshot([row(state: "waiting", turn: "open", since: 9_500_000)], .codex), into: &registry)
        let waiting = try #require(registry.rows.first)
        #expect(waiting.needsUser)
        #expect(waiting.since == Date(timeIntervalSince1970: 9500))
        // Answered: the turn carries on.
        project(snapshot([row(state: "unknown", turn: "open")], .codex), into: &registry, at: now.addingTimeInterval(5))
        #expect(registry.rows.first?.observed == .working)
    }

    @Test func aCodexSessionClosedMidTurnEndsAsExited() {
        var registry = SessionRegistry()
        project(snapshot([row(state: "unknown", turn: "open")], .codex), into: &registry)
        project(snapshot([row(state: "unknown", turn: "open", pid: nil, liveness: "exited")], .codex), into: &registry,
                at: now.addingTimeInterval(5))
        #expect(registry.rows.first?.condition == .ended(.exited))
        // A closed rollout this run never tracked is not news.
        var fresh = SessionRegistry()
        project(snapshot([row(state: "unknown", turn: "completed", pid: nil, liveness: "exited")], .codex), into: &fresh)
        #expect(fresh.rows.isEmpty)
    }

    @Test func anotherAgentsReportLeavesRowsAlone() {
        var registry = SessionRegistry()
        project(snapshot([row()]), into: &registry)
        project(snapshot([], .pi), into: &registry, at: now.addingTimeInterval(5))
        #expect(registry.rows.first?.condition == .current)
    }

    @Test func reapplyingTheSameSnapshotKeepsTheStart() {
        var registry = SessionRegistry()
        let input = snapshot([row(state: "waiting", since: 9_000_000)])
        project(input, into: &registry)
        project(input, into: &registry, at: now.addingTimeInterval(7200))
        #expect(registry.rows.first?.since == Date(timeIntervalSince1970: 9000))
        #expect(registry.rows.first?.needsUser == true)
    }

    @Test func oversizedSnapshotKeepsWaitsAndStableRowsAcrossProviderOrder() {
        let claude = (0..<SessionRegistry.maxRows).map {
            row("claude-\($0)", state: $0 == 0 ? "waiting" : "idle", pid: Int32($0 + 1))
        }
        let pi = (0..<SessionRegistry.maxRows).map {
            row("pi-\($0)", state: $0 == 0 ? "working" : "idle", pid: Int32($0 + 1000))
        }
        var input = WatchSnapshot(version: 1, mode: "live", reports: [
            .init(provider: "claude", coverage: "complete", sessions: claude),
            .init(provider: "pi", coverage: "complete", sessions: pi),
        ])
        var registry = SessionRegistry()
        project(input, into: &registry)
        let retained = Set(registry.rowsByKey.keys)
        #expect(retained.count == SessionRegistry.maxRows)
        #expect(registry.rows.prefix(2).map(\.observed) == [.waiting, .working])
        input.reports.reverse()
        project(input, into: &registry, at: now.addingTimeInterval(1))
        #expect(Set(registry.rowsByKey.keys) == retained)
        #expect(registry.nextDeadline == nil)
    }

    @Test func aSwiftAdapterOwnsItsProvidersRows() {
        var registry = SessionRegistry()
        project(snapshot([row()]), into: &registry)
        snapshot([], coverage: "partial").apply(
            to: &registry, swiftProviders: [.claude], now: now.addingTimeInterval(5), quietLimit: quiet)
        #expect(registry.rows.first?.condition == .current)
    }
}
