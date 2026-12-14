// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "OhmaiCore",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "OhmaiCore", targets: ["OhmaiCore"]),
        .library(name: "OhmaiObserver", targets: ["OhmaiObserver"]),
        .library(name: "OhmaiPower", targets: ["OhmaiPower"]),
        .library(name: "OhmaiLidXPC", targets: ["OhmaiLidXPC"]),
        .library(name: "OhmaiLidHelperCore", targets: ["OhmaiLidHelperCore"]),
        .library(name: "OhmaiAdapterSupport", targets: ["OhmaiAdapterSupport"]),
        .library(name: "OhmaiClaudeAdapter", targets: ["OhmaiClaudeAdapter"]),
        .library(name: "OhmaiCodexAdapter", targets: ["OhmaiCodexAdapter"]),
        .library(name: "OhmaiPiAdapter", targets: ["OhmaiPiAdapter"]),
        .library(name: "OhmaiUsage", targets: ["OhmaiUsage"]),
        .library(name: "OhmaiTranscripts", targets: ["OhmaiTranscripts"]),
        .library(name: "OhmaiLedger", targets: ["OhmaiLedger"]),
    ],
    targets: [
        // Domain types, leases and the pure `Policy`. Foundation only: no I/O.
        .target(name: "OhmaiCore"),
        // Session observer client. No access to power assertions or the usage ledger.
        .target(name: "OhmaiObserver", dependencies: ["OhmaiCore"]),
        .testTarget(
            name: "OhmaiObserverTests",
            dependencies: ["OhmaiObserver", "OhmaiAdapterSupport", "OhmaiClaudeAdapter", "OhmaiCodexAdapter", "OhmaiPiAdapter"]
        ),
        // The XPC contract shared by the app and the lid helper. Foundation only.
        .target(name: "OhmaiLidXPC"),
        // Reads the power source and thermal state. Shared by the app and the root helper.
        .target(name: "OhmaiPowerSource", dependencies: ["OhmaiCore"]),
        // OS-facing power code: IOPMAssertion, power monitoring, the lid helper client.
        .target(name: "OhmaiPower", dependencies: ["OhmaiCore", "OhmaiPowerSource", "OhmaiLidXPC"]),
        // Everything the root lid helper does, minus `main`. Runs as root: keep it small.
        .target(name: "OhmaiLidHelperCore", dependencies: ["OhmaiCore", "OhmaiPowerSource", "OhmaiLidXPC"]),
        // Shared by adapters: process liveness and start time, exit and directory watchers.
        .target(name: "OhmaiAdapterSupport", dependencies: ["OhmaiCore"]),
        // Claude Code: `~/.claude/sessions/<pid>.json` (undocumented) plus pid liveness.
        .target(name: "OhmaiClaudeAdapter", dependencies: ["OhmaiCore", "OhmaiAdapterSupport"]),
        // Codex: rollout files (undocumented); turn boundaries from line prefixes only.
        .target(name: "OhmaiCodexAdapter", dependencies: ["OhmaiCore", "OhmaiAdapterSupport"]),
        // pi: status files written by ohmai's own pi extension (bundled as a resource).
        .target(
            name: "OhmaiPiAdapter",
            dependencies: ["OhmaiCore", "OhmaiAdapterSupport"],
            resources: [.copy("Resources/ohmai.ts")]
        ),
        // Usage records, the bundled price table, month-over-month comparison. Pure.
        .target(name: "OhmaiUsage", dependencies: ["OhmaiCore"], resources: [.copy("Resources/prices.json")]),
        .testTarget(name: "OhmaiUsageTests", dependencies: ["OhmaiUsage"]),
        // THE privacy boundary: the only module that reads transcripts. Returns usage records only.
        .target(name: "OhmaiTranscripts", dependencies: ["OhmaiCore", "OhmaiUsage"]),
        // SQLite usage store (system libsqlite3) and the incremental importer.
        .target(
            name: "OhmaiLedger",
            dependencies: ["OhmaiCore", "OhmaiUsage", "OhmaiTranscripts"],
            linkerSettings: [.linkedLibrary("sqlite3")]
        ),
        .testTarget(name: "OhmaiLedgerTests", dependencies: ["OhmaiLedger"]),
        .testTarget(name: "OhmaiTranscriptsTests", dependencies: ["OhmaiTranscripts"], resources: [.copy("Fixtures")]),
        .testTarget(name: "OhmaiCoreTests", dependencies: ["OhmaiCore"]),
        .testTarget(name: "OhmaiPowerTests", dependencies: ["OhmaiPower", "OhmaiPowerSource"]),
        .testTarget(name: "OhmaiLidHelperCoreTests", dependencies: ["OhmaiLidHelperCore"]),
        .testTarget(
            name: "OhmaiClaudeAdapterTests",
            dependencies: ["OhmaiClaudeAdapter", "OhmaiAdapterSupport"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "OhmaiPiAdapterTests",
            dependencies: ["OhmaiPiAdapter", "OhmaiAdapterSupport"],
            resources: [.copy("Fixtures")]
        ),
        .testTarget(
            name: "OhmaiCodexAdapterTests",
            dependencies: ["OhmaiCodexAdapter", "OhmaiAdapterSupport"],
            resources: [.copy("Fixtures")]
        ),
    ]
)
