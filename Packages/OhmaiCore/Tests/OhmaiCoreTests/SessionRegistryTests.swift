import Foundation
import Testing
@testable import OhmaiCore

private func seen(
    _ observed: SessionRow.Observed, _ id: String = "s1", at: Date, since: Date? = nil,
    evidence: Date? = nil, pid: Int32? = nil, agent: Agent = .claude, project: String? = nil
) -> SessionObservation {
    SessionObservation(
        key: key(id, agent: agent, pid: pid), observed: observed, at: at, since: since,
        evidence: evidence, project: project)
}

@Suite("SessionRegistry")
struct SessionRegistryTests {
    @Test func aWaitPastTheCapStaysVisible() {
        var registry = SessionRegistry()
        registry.observe(seen(.waiting, at: t0, since: t0), now: t0)
        // Far past the waiting cap: the lease is long gone, the row is not.
        let later = t0.plus(minutes: 180)
        registry.observe(seen(.waiting, at: later, since: t0), now: later)
        registry.prune(now: later)
        let row = registry.rows[0]
        #expect(row.needsUser)
        #expect(row.since == t0)
    }

    @Test func repeatedReadingsKeepTheOriginalStart() {
        var registry = SessionRegistry()
        registry.observe(seen(.working, at: t0), now: t0)
        registry.observe(seen(.working, at: t0.plus(minutes: 5)), now: t0.plus(minutes: 5))
        #expect(registry.rows[0].since == t0)
        #expect(registry.rows[0].lastObservedAt == t0.plus(minutes: 5))
    }

    @Test func theAgentsStartOnlyMovesEarlier() {
        var registry = SessionRegistry()
        registry.observe(seen(.waiting, at: t0, since: t0), now: t0)
        registry.observe(seen(.waiting, at: t0.plus(minutes: 2), since: t0.plus(minutes: 1)), now: t0.plus(minutes: 2))
        #expect(registry.rows[0].since == t0)
        registry.observe(seen(.waiting, at: t0.plus(minutes: 3), since: t0.plus(minutes: -4)), now: t0.plus(minutes: 3))
        #expect(registry.rows[0].since == t0.plus(minutes: -4))
    }

    @Test func aNewStateStartsANewClock() {
        var registry = SessionRegistry()
        registry.observe(seen(.working, at: t0), now: t0)
        registry.observe(seen(.waiting, at: t0.plus(minutes: 9), since: t0.plus(minutes: 8)), now: t0.plus(minutes: 9))
        #expect(registry.rows[0].observed == .waiting)
        #expect(registry.rows[0].since == t0.plus(minutes: 8))
    }

    @Test func futureTimesAreClamped() {
        var registry = SessionRegistry()
        let future = t0.plus(minutes: 60)
        registry.observe(seen(.working, at: future, since: future, evidence: future), now: t0)
        let row = registry.rows[0]
        #expect(row.since == t0)
        #expect(row.lastObservedAt == t0)
        #expect(row.lastEvidenceAt == t0)
    }

    @Test func olderReadingsAreIgnored() {
        var registry = SessionRegistry()
        registry.observe(seen(.waiting, at: t0.plus(minutes: 5)), now: t0.plus(minutes: 5))
        registry.observe(seen(.working, at: t0.plus(minutes: 2)), now: t0.plus(minutes: 6))
        #expect(registry.rows[0].observed == .waiting)
    }

    @Test func anExitShowsEndedThenIsDropped() {
        var registry = SessionRegistry()
        registry.observe(seen(.working, at: t0), now: t0)
        let end = t0.plus(minutes: 1)
        registry.apply(ActivityEvent(session: key(), activity: .gone, at: end, reason: .exited), now: end)
        #expect(registry.rows[0].condition == .ended(.exited))
        #expect(registry.rows[0].observed == .working)
        #expect(registry.nextDeadline == end.addingTimeInterval(SessionRegistry.retention))

        registry.prune(now: end.plus(minutes: 14))
        #expect(registry.rows.count == 1)
        registry.prune(now: end.addingTimeInterval(SessionRegistry.retention))
        #expect(registry.rows.isEmpty)
    }

    @Test func aDoneSessionThatEndsJustLeaves() {
        var registry = SessionRegistry()
        registry.observe(seen(.idle, at: t0), now: t0)
        registry.end(key(), reason: .exited, now: t0.plus(minutes: 1))
        #expect(registry.rows.isEmpty)
    }

    @Test func aReadingFromBeforeTheEndCantRevive() {
        var registry = SessionRegistry()
        registry.observe(seen(.working, at: t0), now: t0)
        registry.end(key(), reason: .exited, now: t0.plus(minutes: 2))
        registry.observe(seen(.working, at: t0.plus(minutes: 1)), now: t0.plus(minutes: 3))
        #expect(registry.rows[0].condition == .ended(.exited))
        registry.observe(seen(.working, at: t0.plus(minutes: 4)), now: t0.plus(minutes: 4))
        #expect(registry.rows[0].condition == .current)
        #expect(registry.rows[0].since == t0.plus(minutes: 4))
    }

    @Test func losingTheSourceUnconfirmsAndNeverEnds() {
        var registry = SessionRegistry()
        registry.observe(seen(.waiting, at: t0, since: t0), now: t0)
        registry.observe(seen(.working, "s2", at: t0, agent: .codex), now: t0)
        registry.unconfirm(agents: [.claude], now: t0.plus(minutes: 1))
        let claude = registry.rowsByKey[key()]!
        #expect(claude.condition == .unconfirmed)
        #expect(claude.observed == .waiting)
        #expect(!claude.needsUser)
        #expect(registry.rowsByKey[key("s2", agent: .codex)]!.condition == .current)

        // Seen again: confirmed, and the wait keeps its start.
        registry.observe(seen(.waiting, at: t0.plus(minutes: 2), since: t0), now: t0.plus(minutes: 2))
        let back = registry.rowsByKey[key()]!
        #expect(back.condition == .current)
        #expect(back.since == t0)
        #expect(back.heldUntil == nil)
    }

    @Test func anUnconfirmedRowIsDroppedIfNeverSeenAgain() {
        var registry = SessionRegistry()
        registry.observe(seen(.working, at: t0), now: t0)
        registry.unconfirm(agents: Set(Agent.allCases), now: t0)
        registry.prune(now: t0.addingTimeInterval(SessionRegistry.retention))
        #expect(registry.rows.isEmpty)
    }

    @Test func aCompleteReportEndsWhatItNoLongerLists() {
        var registry = SessionRegistry()
        registry.observe(seen(.working, "a", at: t0), now: t0)
        registry.observe(seen(.working, "b", at: t0, pid: 101), now: t0)
        registry.observe(seen(.working, "c", at: t0, agent: .pi), now: t0)
        registry.reconcile(agent: .claude, present: [key("a")], reason: .exited, now: t0.plus(minutes: 1))
        #expect(registry.rowsByKey[key("a")]!.condition == .current)
        #expect(registry.rowsByKey[key("b", pid: 101)]!.condition == .ended(.exited))
        #expect(registry.rowsByKey[key("c", agent: .pi)]!.condition == .current)
    }

    @Test func twoSessionsInOneDirectoryStayDistinct() {
        var registry = SessionRegistry()
        registry.observe(seen(.working, "a", at: t0, project: "/w/app"), now: t0)
        registry.observe(seen(.waiting, "b", at: t0, pid: 101, project: "/w/app"), now: t0)
        #expect(registry.rows.map(\.observed) == [.waiting, .working])
    }

    @Test func aReusedPidIsANewSession() {
        var registry = SessionRegistry()
        registry.observe(seen(.working, "old", at: t0, pid: 100), now: t0)
        registry.reconcile(agent: .claude, present: [], reason: .exited, now: t0.plus(minutes: 1))
        registry.observe(seen(.working, "new", at: t0.plus(minutes: 2), pid: 100), now: t0.plus(minutes: 2))
        // The old process had exited: its row stays, it was not replaced.
        #expect(registry.rowsByKey[key("old", pid: 100)]!.condition == .ended(.exited))
        #expect(registry.rowsByKey[key("new", pid: 100)]!.since == t0.plus(minutes: 2))
    }

    @Test func aNewConversationInTheSameProcessReplacesTheRow() {
        var registry = SessionRegistry()
        registry.observe(seen(.waiting, "before", at: t0, pid: 100), now: t0)
        // `/clear`: the same process's status file now names another conversation.
        let later = t0.plus(minutes: 1)
        registry.withBatch {
            $0.observe(seen(.idle, "after", at: later, pid: 100), now: later)
            $0.reconcile(agent: .claude, present: [key("after", pid: 100)], reason: .exited, now: later)
        }
        #expect(registry.rows.map(\.key) == [key("after", pid: 100)])
        // Another process, or another agent, with its own pid is untouched.
        registry.observe(seen(.working, "other", at: later, pid: 101), now: later)
        registry.observe(seen(.working, "pi", at: later, pid: 100, agent: .pi), now: later)
        #expect(registry.rows.count == 3)
    }

    @Test func goneReasonsFromTheAdapters() {
        var registry = SessionRegistry()
        for id in ["q", "f", "u", "n"] { registry.observe(seen(.working, id, at: t0, evidence: t0), now: t0) }
        let now = t0.plus(minutes: 61)
        let gone = { (id: String, reason: GoneReason?) in
            ActivityEvent(session: key(id), activity: .gone, at: now, reason: reason)
        }
        registry.apply(gone("q", .quiet), now: now)
        registry.apply(gone("f", .finished), now: now)
        registry.apply(gone("u", .unrecognized), now: now)
        registry.apply(gone("n", nil), now: now)

        let quiet = registry.rowsByKey[key("q")]!
        #expect(quiet.observed == .quiet && quiet.condition == .current)
        #expect(quiet.since == t0, "quiet counts from the last sign of work")
        let done = registry.rowsByKey[key("f")]!
        #expect(done.observed == .idle && done.since == now)
        #expect(registry.rowsByKey[key("u")]!.condition == .unconfirmed)
        #expect(registry.rowsByKey[key("n")]!.condition == .ended(.notObserved))

        // Held states the adapter won't repeat are dropped after the retention.
        registry.prune(now: now.addingTimeInterval(SessionRegistry.retention))
        #expect(registry.rows.isEmpty)
    }

    @Test func goneForAnUnknownSessionAddsNothing() {
        var registry = SessionRegistry()
        for reason in [GoneReason.exited, .quiet, .finished, .unrecognized] {
            registry.apply(ActivityEvent(session: key(), activity: .gone, at: t0, reason: reason), now: t0)
        }
        #expect(registry.rows.isEmpty)
    }

    @Test func orderPutsTheUserFirst() {
        var registry = SessionRegistry()
        registry.observe(seen(.idle, "done", at: t0), now: t0)
        registry.observe(seen(.quiet, "quiet", at: t0), now: t0)
        registry.observe(seen(.working, "work2", at: t0.plus(minutes: 1)), now: t0.plus(minutes: 1))
        registry.observe(seen(.working, "work1", at: t0), now: t0.plus(minutes: 1))
        registry.observe(seen(.waiting, "wait", at: t0.plus(minutes: 1)), now: t0.plus(minutes: 1))
        registry.observe(seen(.working, "lost", at: t0), now: t0.plus(minutes: 1))
        registry.unconfirm(key("lost"), now: t0.plus(minutes: 1))
        registry.observe(seen(.working, "gone", at: t0), now: t0.plus(minutes: 1))
        registry.end(key("gone"), reason: .exited, now: t0.plus(minutes: 1))
        #expect(registry.rows.map(\.key.sessionId) == ["wait", "work1", "work2", "quiet", "done", "lost", "gone"])
    }

    @Test func historyRecordsWhatChangedWhileAway() throws {
        var registry = SessionRegistry()
        registry.observe(seen(.working, at: t0, since: t0), now: t0)
        let asked = t0.plus(minutes: 120)
        registry.observe(seen(.waiting, at: asked, since: asked), now: asked)
        let answered = t0.plus(minutes: 160)
        registry.observe(seen(.working, at: answered, since: answered), now: answered)
        let row = try #require(registry.rows.first)
        #expect(row.observed == .working && row.since == answered)
        #expect(row.history == [
            .init(observed: .working, since: t0, until: asked),
            .init(observed: .waiting, since: asked, until: answered),
        ])
        // The same state again adds nothing.
        registry.observe(seen(.working, at: answered.plus(minutes: 1)), now: answered.plus(minutes: 1))
        #expect(registry.rows.first?.history.count == 2)
    }

    @Test func historyIsBoundedAndSkipsEmptySpans() throws {
        var registry = SessionRegistry()
        var time = t0
        registry.observe(seen(.working, at: time, since: time), now: time)
        for step in 1...20 {
            time = t0.plus(minutes: Double(step))
            registry.observe(seen(step.isMultiple(of: 2) ? .working : .waiting, at: time, since: time), now: time)
        }
        let row = try #require(registry.rows.first)
        #expect(row.history.count == SessionRow.historyLimit)
        #expect(row.history.last?.until == time)
        // A new state the agent dates before the current one began adds no span.
        registry.observe(seen(.idle, at: time.plus(minutes: 1), since: time.plus(minutes: -5)), now: time.plus(minutes: 1))
        #expect(registry.rows.first?.history.last?.until == time)
    }

    @Test func endedRowsAreBounded() {
        var registry = SessionRegistry()
        for i in 0..<(SessionRegistry.maxEnded + 5) {
            let at = t0.plus(minutes: Double(i))
            registry.observe(seen(.working, "s\(i)", at: at), now: at)
            registry.end(key("s\(i)"), reason: .exited, now: at)
        }
        #expect(registry.rows.count == SessionRegistry.maxEnded)
        #expect(registry.rowsByKey[key("s0")] == nil)
        #expect(registry.rowsByKey[key("s\(SessionRegistry.maxEnded + 4)")] != nil)
    }

    @Test func theRegistryIsBounded() {
        var registry = SessionRegistry()
        for i in 0..<(SessionRegistry.maxRows + 10) {
            registry.observe(seen(.working, "s\(i)", at: t0), now: t0)
        }
        #expect(registry.rowsByKey.count == SessionRegistry.maxRows)
    }

    @Test func adapterBatchMakesRoomForArrivalsBeforeEvictingLiveRows() {
        var registry = SessionRegistry()
        let waiting = (0..<SessionRegistry.maxRows).map {
            ActivityEvent(session: key("w\($0)"), activity: .waiting, at: t0)
        }
        registry.apply(waiting, now: t0)
        let now = t0.plus(minutes: 1)
        // Scans deliver new activity before departures. Evicting on insertion would
        // discard this idle row even though a slot opens later in the same batch.
        registry.apply([
            ActivityEvent(session: key("new"), activity: .idle, at: now),
            ActivityEvent(session: waiting[0].session, activity: .gone, at: now, reason: .exited),
        ], now: now)
        #expect(registry.rowsByKey.count == SessionRegistry.maxRows)
        #expect(registry.rowsByKey[key("new")]?.observed == .idle)
        #expect(registry.rowsByKey[waiting[0].session] == nil)
        #expect(registry.nextDeadline == nil)

        registry.apply(waiting.dropFirst().map {
            ActivityEvent(session: $0.session, activity: .gone, at: now, reason: .exited)
        }, now: now)
        #expect(registry.rows.count(where: \.hasEnded) == SessionRegistry.maxEnded)
        #expect(registry.nextDeadline == now.addingTimeInterval(SessionRegistry.retention))
    }

    @Test func goneWithoutReasonIsDroppedFromEvents() {
        let event = ActivityEvent(session: key(), activity: .busy, at: t0, reason: .exited)
        #expect(event.reason == nil)
    }
}
