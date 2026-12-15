import Foundation
@testable import OhmaiCore

let t0 = Date(timeIntervalSinceReferenceDate: 800_000_000)

/// One status file per process means one conversation per pid, so by default each
/// conversation gets its own pid, derived from its id. Pass `pid` to share one.
func key(_ id: String = "s1", agent: Agent = .claude, pid: Int32? = nil) -> SessionKey {
    SessionKey(agent: agent, sessionId: id, pid: pid ?? defaultPid(id))
}

func defaultPid(_ id: String) -> Int32 {
    1000 + Int32(id.unicodeScalars.reduce(UInt32(5381)) { ($0 &* 33) &+ $1.value } % 90_000)
}

func busyLease(_ id: String = "s1", at: Date = t0) -> Lease {
    Lease(session: key(id), kind: .busy, grantedAt: at, lastSignalAt: at)
}

func waitingLease(_ id: String = "s1", since: Date = t0, lastSignal: Date? = nil) -> Lease {
    Lease(session: key(id), kind: .waiting(since: since), grantedAt: since, lastSignalAt: lastSignal ?? since)
}

extension Date {
    func plus(minutes: Double) -> Date { addingTimeInterval(minutes * 60) }
}
