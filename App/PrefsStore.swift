import Foundation
import Observation
import OhmaiCore

/// Persists `Prefs` in UserDefaults.
@MainActor
@Observable
final class PrefsStore {
    var prefs: Prefs {
        didSet {
            guard prefs != oldValue else { return }
            save()
            onChange?()
        }
    }

    @ObservationIgnored var onChange: (() -> Void)?
    @ObservationIgnored private let defaults: UserDefaults

    /// Read once at startup. Allows a signed installation to use Swift alone.
    var disableRustObserver: Bool { defaults.bool(forKey: "disableRustObserver") }

    private enum Key {
        static let keepAwakeEnabled = "keepAwakeEnabled"
        static let keepDisplayAwake = "keepDisplayAwake"
        static let batteryFloorPercent = "batteryFloorPercent"
        static let signalTimeout = "signalTimeoutSeconds"
        static let waitingCap = "waitingCapSeconds"
        static let busyQuietLimit = "busyQuietLimitSeconds"
        static let lidClosedModeEnabled = "lidClosedModeEnabled"
        static let lidClosedBatteryFloorPercent = "lidClosedBatteryFloorPercent"
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        let d = Prefs.default
        defaults.register(defaults: [
            Key.keepAwakeEnabled: d.keepAwakeEnabled,
            Key.keepDisplayAwake: d.keepDisplayAwake,
            Key.batteryFloorPercent: d.batteryFloorPercent,
            Key.signalTimeout: d.signalTimeout,
            Key.waitingCap: d.waitingCap,
            Key.busyQuietLimit: d.busyQuietLimit,
            Key.lidClosedModeEnabled: d.lidClosedModeEnabled,
            Key.lidClosedBatteryFloorPercent: d.lidClosedBatteryFloorPercent,
        ])
        prefs = Prefs(
            keepAwakeEnabled: defaults.bool(forKey: Key.keepAwakeEnabled),
            keepDisplayAwake: defaults.bool(forKey: Key.keepDisplayAwake),
            batteryFloorPercent: defaults.integer(forKey: Key.batteryFloorPercent),
            lidClosedModeEnabled: defaults.bool(forKey: Key.lidClosedModeEnabled),
            lidClosedBatteryFloorPercent: defaults.integer(forKey: Key.lidClosedBatteryFloorPercent),
            signalTimeout: defaults.double(forKey: Key.signalTimeout),
            waitingCap: defaults.double(forKey: Key.waitingCap),
            busyQuietLimit: defaults.double(forKey: Key.busyQuietLimit)
        )
    }

    private func save() {
        defaults.set(prefs.keepAwakeEnabled, forKey: Key.keepAwakeEnabled)
        defaults.set(prefs.keepDisplayAwake, forKey: Key.keepDisplayAwake)
        defaults.set(prefs.batteryFloorPercent, forKey: Key.batteryFloorPercent)
        defaults.set(prefs.signalTimeout, forKey: Key.signalTimeout)
        defaults.set(prefs.waitingCap, forKey: Key.waitingCap)
        defaults.set(prefs.busyQuietLimit, forKey: Key.busyQuietLimit)
        defaults.set(prefs.lidClosedModeEnabled, forKey: Key.lidClosedModeEnabled)
        defaults.set(prefs.lidClosedBatteryFloorPercent, forKey: Key.lidClosedBatteryFloorPercent)
    }
}
