import Foundation
import Testing
@testable import OhmaiAdapterSupport

private struct FakeTable: ProcessTable {
    let entries: [ProcessEntry]
    func entry(_ pid: Int32) -> ProcessEntry? { entries.first { $0.pid == pid } }
}

private final class FakeTmux: TmuxRunning, @unchecked Sendable {
    var replies: [String: String]
    private(set) var calls: [[String]] = []
    init(_ replies: [String: String]) { self.replies = replies }
    func run(_ arguments: [String]) -> String? {
        calls.append(arguments)
        return replies[arguments.first ?? ""]
    }
}

private func p(_ pid: Int32, _ parent: Int32, _ name: String, tty: Bool = true) -> ProcessEntry {
    ProcessEntry(pid: pid, parent: parent, name: name, hasTerminal: tty)
}

@Suite("Tmux")
struct TmuxTests {
    /// tmux server 20 → zsh 21 (the pane's process) → claude 22
    private let table = FakeTable(entries: [p(20, 1, "tmux", tty: false), p(21, 20, "zsh"), p(22, 21, "claude")])

    @Test func locatesTheServerAndThePanesProcess() {
        let found = Tmux.locate(22, in: table)
        #expect(found?.server == 20)
        #expect(found?.panePid == 21)
        #expect(Tmux.locate(99, in: table) == nil)
        // A tmux client has a terminal: a session under it isn't in that client's pane.
        let client = FakeTable(entries: [p(30, 1, "tmux"), p(31, 30, "claude")])
        #expect(Tmux.locate(31, in: client) == nil)
    }

    @Test func findsThePaneOnlyOnTheSameServer() {
        let fake = FakeTmux(["display-message": "20\n", "list-panes": "17 %0\n21 %4\n"])
        #expect(Tmux(runner: fake).pane(server: 20, panePid: 21) == "%4")
        #expect(Tmux(runner: fake).pane(server: 20, panePid: 99) == nil)
        fake.replies["display-message"] = "5582\n"
        #expect(Tmux(runner: fake).pane(server: 20, panePid: 21) == nil)
    }

    @Test func rejectsAPaneIDThatIsntOne() {
        let fake = FakeTmux(["display-message": "20", "list-panes": "21 -t\n"])
        #expect(Tmux(runner: fake).pane(server: 20, panePid: 21) == nil)
        #expect(!Tmux(runner: fake).show(pane: "-x", on: TmuxClient(pid: 1, tty: "/dev/ttys001", activity: 0)))
        #expect(fake.calls.allSatisfy { $0.first != "switch-client" })
    }

    @Test func clientsComeMostRecentFirstAndBadLinesAreSkipped() {
        let fake = FakeTmux(["list-clients": "100 40 /dev/ttys001\n300 41 /dev/ttys002\nx 42 /dev/ttys003\n200 43 nowhere\n"])
        #expect(Tmux(runner: fake).clients().map(\.pid) == [41, 40])
    }

    @Test func showSwitchesThatClientToThePane() {
        let fake = FakeTmux(["switch-client": ""])
        #expect(Tmux(runner: fake).show(pane: "%4", on: TmuxClient(pid: 41, tty: "/dev/ttys002", activity: 0)))
        #expect(fake.calls == [["switch-client", "-c", "/dev/ttys002", "-t", "%4"]])
    }
}
