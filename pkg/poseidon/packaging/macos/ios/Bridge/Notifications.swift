import Foundation
import UserNotifications

/// Opens a notification's target in the app: host, target. Returns whether it opened.
public typealias NotificationOpener = @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Bool

private let hostKey = "host"
private let targetKey = "target"
private let preferencePrefix = "notifications."

/// Holds a tapped notification until the app can open its target.
private final class NotificationRouter: NSObject, UNUserNotificationCenterDelegate {
    static let shared = NotificationRouter()

    private let lock = NSLock()
    private var opener: NotificationOpener?
    private var pending: (host: String, target: String)?

    func bind(_ opener: NotificationOpener) {
        lock.lock()
        self.opener = opener
        lock.unlock()
        UNUserNotificationCenter.current().delegate = self
    }

    func openPending() {
        lock.lock()
        let opener = self.opener
        let pending = self.pending
        lock.unlock()
        guard let opener, let pending else { return }
        let opened = pending.host.withCString { host in
            pending.target.withCString { target in opener(host, target) }
        }
        guard opened else { return }
        lock.lock()
        if let current = self.pending, current == pending {
            self.pending = nil
        }
        lock.unlock()
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let info = response.notification.request.content.userInfo
        if let host = info[hostKey] as? String, let target = info[targetKey] as? String {
            lock.lock()
            pending = (host, target)
            lock.unlock()
            openPending()
        }
        completionHandler()
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .list, .sound])
    }
}

private func preference(_ key: String, _ fallback: Bool) -> Bool {
    UserDefaults.standard.object(forKey: preferencePrefix + key) as? Bool ?? fallback
}

private func clearNotifications() {
    let center = UNUserNotificationCenter.current()
    center.removeAllDeliveredNotifications()
    center.removeAllPendingNotificationRequests()
}

@_cdecl("yach_ios_notification_preference")
public func yachNotificationPreference(_ key: UnsafePointer<CChar>?, _ fallback: Bool) -> Bool {
    guard let key else { return fallback }
    return preference(String(cString: key), fallback)
}

@_cdecl("yach_ios_set_notification_preference")
public func yachSetNotificationPreference(_ key: UnsafePointer<CChar>?, _ enabled: Bool) -> Bool {
    guard let key else { return false }
    let preferenceKey = String(cString: key)
    UserDefaults.standard.set(enabled, forKey: preferencePrefix + preferenceKey)
    if preferenceKey == "enabled" {
        if enabled {
            UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
        } else {
            clearNotifications()
        }
    }
    return true
}

@_cdecl("yach_ios_post_notification")
public func yachPostNotification(
    _ event: UnsafePointer<CChar>?,
    _ fallback: Bool,
    _ host: UnsafePointer<CChar>?,
    _ target: UnsafePointer<CChar>?,
    _ tag: UnsafePointer<CChar>?,
    _ title: UnsafePointer<CChar>?
) {
    guard let event, let host, let target, let tag, let title else { return }
    guard preference("enabled", false), preference(String(cString: event), fallback) else { return }
    let identifier = String(cString: tag)
    let content = UNMutableNotificationContent()
    content.title = String(cString: title)
    content.sound = .default
    content.userInfo = [hostKey: String(cString: host), targetKey: String(cString: target)]
    let center = UNUserNotificationCenter.current()
    center.getNotificationSettings { settings in
        switch settings.authorizationStatus {
        case .authorized, .provisional, .ephemeral:
            center.add(UNNotificationRequest(identifier: identifier, content: content, trigger: nil))
        default:
            break
        }
    }
}

@_cdecl("yach_ios_cancel_notification")
public func yachCancelNotification(_ tag: UnsafePointer<CChar>?) {
    guard let tag else { return }
    let identifiers = [String(cString: tag)]
    let center = UNUserNotificationCenter.current()
    center.removeDeliveredNotifications(withIdentifiers: identifiers)
    center.removePendingNotificationRequests(withIdentifiers: identifiers)
}

@_cdecl("yach_ios_clear_notifications")
public func yachClearNotifications() {
    clearNotifications()
}

/// Registers the opener and starts receiving notification taps.
@_cdecl("yach_ios_bind_notification_opener")
public func yachBindNotificationOpener(_ opener: NotificationOpener) {
    NotificationRouter.shared.bind(opener)
}

/// Retries a tapped notification the app could not open yet.
@_cdecl("yach_ios_open_pending_notification")
public func yachOpenPendingNotification() {
    NotificationRouter.shared.openPending()
}
