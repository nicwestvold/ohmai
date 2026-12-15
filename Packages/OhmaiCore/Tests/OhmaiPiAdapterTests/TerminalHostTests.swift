import Darwin
import Testing
@testable import OhmaiAdapterSupport

private struct FakeTable: ProcessTable {
    let entries: [ProcessEntry]
    func entry(_ pid: Int32) -> ProcessEntry? { entries.first { $0.pid == pid } }
}

private func p(_ pid: Int32, _ parent: Int32, _ name: String, tty: Bool = true) -> ProcessEntry {
    ProcessEntry(pid: pid, parent: parent, name: name, hasTerminal: tty)
}

@Suite("TerminalHost")
struct TerminalHostTests {
    /// ghostty(10) → login(11) → zsh(12) → claude(13)
    private let ghostty = [p(10, 1, "ghostty", tty: false), p(11, 10, "login"), p(12, 11, "zsh"), p(13, 12, "claude")]
    /// tmux server(20, no terminal) → zsh(21) → claude(22); a client in Ghostty: zsh(12) → tmux(30)
    private let tmux = [p(20, 1, "tmux", tty: false), p(21, 20, "zsh"), p(22, 21, "claude"), p(30, 12, "tmux")]

    @Test func walksUpToTheTerminalApp() {
        let table = FakeTable(entries: ghostty)
        #expect(TerminalHost.find(for: 13, in: table, resolve: { $0 == 10 ? "Ghostty" : nil }) == "Ghostty")
    }

    @Test func aSessionInTmuxGoesThroughAnAttachedClient() {
        let table = FakeTable(entries: ghostty + tmux)
        #expect(TerminalHost.find(for: 22, in: table, resolve: { $0 == 10 ? "Ghostty" : nil }) == "Ghostty")
    }

    @Test func tmuxWithNoAttachedClientFindsNothing() {
        let table = FakeTable(entries: ghostty + tmux.filter { $0.pid != 30 })
        #expect(TerminalHost.find(for: 22, in: table, resolve: { $0 == 10 ? "Ghostty" : nil }) == nil)
    }

    @Test func aServerProcessCanStandForItsApp() {
        // Rex runs shells under its own background server.
        let table = FakeTable(entries: [p(40, 1, "rex", tty: false), p(41, 40, "login"), p(42, 41, "claude")])
        #expect(TerminalHost.find(for: 42, in: table, resolve: { $0 == 40 ? "Rex" : nil }) == "Rex")
    }

    @Test func cyclesAndUnknownPidsEnd() {
        let looped = FakeTable(entries: [p(50, 51, "a"), p(51, 50, "b")])
        #expect(TerminalHost.find(for: 50, in: looped, resolve: { _ in String?.none }) == nil)
        #expect(TerminalHost.ancestors(of: 50, in: looped).count == 2)
        #expect(TerminalHost.find(for: 99, in: looped, resolve: { _ in "x" }) == nil)
    }

    @Test func theRealTableSeesThisProcessAndItsParent() throws {
        let table = DarwinProcessTable()
        let me = try #require(table.entry(getpid()))
        #expect(me.parent == getppid())
        #expect(table.entry(me.parent) != nil)
    }
}
