import Foundation
import UIKit

public typealias NetworkNotifier = @convention(c) () -> Void

private final class NetworkLifecycle {
    static let shared = NetworkLifecycle()

    private let lock = NSLock()
    private var notifier: NetworkNotifier?
    private var observer: NSObjectProtocol?

    func bind(_ notifier: NetworkNotifier) {
        lock.lock()
        self.notifier = notifier
        if observer == nil {
            observer = NotificationCenter.default.addObserver(
                forName: UIApplication.didBecomeActiveNotification,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.notify()
            }
        }
        lock.unlock()
    }

    private func notify() {
        lock.lock()
        let notifier = self.notifier
        lock.unlock()
        notifier?()
    }
}

/// Registers the callback used when the app becomes active.
@_cdecl("yach_ios_bind_network_notifier")
public func yachBindNetworkNotifier(_ notify: NetworkNotifier) {
    NetworkLifecycle.shared.bind(notify)
}

private final class VoiceLifecycle {
    static let shared = VoiceLifecycle()

    private let lock = NSLock()
    private var notifier: NetworkNotifier?
    private var observer: NSObjectProtocol?

    func bind(_ notifier: NetworkNotifier) {
        lock.lock()
        self.notifier = notifier
        if observer == nil {
            observer = NotificationCenter.default.addObserver(
                forName: UIApplication.willResignActiveNotification,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.notify()
            }
        }
        lock.unlock()
    }

    private func notify() {
        lock.lock()
        let notifier = self.notifier
        lock.unlock()
        notifier?()
    }
}

/// Registers the voice interruption callback.
@_cdecl("yach_ios_bind_voice_background_notifier")
public func yachBindVoiceBackgroundNotifier(_ notify: NetworkNotifier) {
    VoiceLifecycle.shared.bind(notify)
}
