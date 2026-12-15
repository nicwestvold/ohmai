import Foundation
import Testing
@testable import OhmaiCore

@Suite("SettledSummary")
struct SettledSummaryTests {
    private func registry(_ sessions: [(String, SessionRow.Observed, String, Agent)]) -> SessionRegistry {
        var registry = SessionRegistry()
        for (id, observed, project, agent) in sessions {
            registry.observe(SessionObservation(
                key: key(id, agent: agent), observed: observed, at: t0, project: "/work/\(project)"), now: t0)
        }
        return registry
    }

    @Test func fewSettledSessionsStayAsRows() {
        let rows = registry([("a", .working, "ohmai", .claude), ("b", .idle, "tala", .claude), ("c", .idle, "x", .pi)]).rows
        let split = SettledSummary.split(rows)
        #expect(split.summary == nil)
        #expect(split.shown.count == 3)
    }

    @Test func manySettledSessionsFoldIntoOneRow() {
        let sessions: [(String, SessionRow.Observed, String, Agent)] =
            [("w", .working, "ohmai", .claude), ("n", .waiting, "tala", .pi)]
            + (1...6).map { ("g\($0)", .idle, "grafana", .claude) }
            + [("d", .idle, "dotfiles", .claude), ("t", .idle, "triage", .claude),
               ("p", .idle, "app", .claude), ("q", .idle, "drafts", .claude), ("r", .idle, "notes", .claude)]
        let split = SettledSummary.split(registry(sessions).rows)
        #expect(split.shown.map(\.key.sessionId).sorted() == ["n", "w"])
        let summary = try! #require(split.summary)
        #expect(summary.rows.count == 11)
        #expect(summary.title == "11 done")
        #expect(summary.projects.hasPrefix("grafana ×6, "))
        #expect(summary.projects.hasSuffix(", +3"))
        #expect(summary.agent == .claude)
    }

    @Test func endedAndUnconfirmedAreCountedApart() {
        var r = registry([("a", .idle, "x", .claude), ("b", .working, "y", .codex), ("c", .working, "z", .claude), ("d", .idle, "z", .claude)])
        r.end(key("b", agent: .codex), reason: .exited, now: t0.plus(minutes: 1))
        r.unconfirm(key("c"), now: t0.plus(minutes: 1))
        let summary = try! #require(SettledSummary.split(r.rows).summary)
        #expect(summary.title == "2 done · 1 ended · 1 unconfirmed")
        #expect(summary.agent == nil)
        #expect(summary.projects == "z ×2, y, x")
    }
}
