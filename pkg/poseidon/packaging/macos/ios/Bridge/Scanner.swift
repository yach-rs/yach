import AVFoundation
import UIKit
import VisionKit

/// Receives the scan result once: context, status, decoded text.
public typealias ScanCallback = @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<CChar>?) -> Void

private enum ScanStatus: Int32 {
    case text = 0
    case cancelled = 1
    case unavailable = 2
    case failed = 3
}

/// The view controller new sheets are presented from.
@MainActor
func topViewController() -> UIViewController? {
    let windows = UIApplication.shared.connectedScenes
        .compactMap { $0 as? UIWindowScene }
        .flatMap(\.windows)
    var controller = (windows.first(where: \.isKeyWindow) ?? windows.first)?.rootViewController
    while let presented = controller?.presentedViewController {
        controller = presented
    }
    return controller
}

/// VisionKit decodes the code; no camera frames reach Yach.
@MainActor
private final class ScanSession: NSObject, DataScannerViewControllerDelegate,
    UIAdaptivePresentationControllerDelegate
{
    static var current: ScanSession?

    private let context: UnsafeMutableRawPointer?
    private let callback: ScanCallback
    private var finished = false
    private weak var sheet: UIViewController?

    init(context: UnsafeMutableRawPointer?, callback: ScanCallback) {
        self.context = context
        self.callback = callback
    }

    func start() {
        guard DataScannerViewController.isSupported, let host = topViewController() else {
            finish(.unavailable)
            return
        }
        AVCaptureDevice.requestAccess(for: .video) { granted in
            Task { @MainActor in
                if granted {
                    self.present(from: host)
                } else {
                    self.finish(.unavailable)
                }
            }
        }
    }

    private func present(from host: UIViewController) {
        guard DataScannerViewController.isAvailable else {
            finish(.unavailable)
            return
        }
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode()],
            qualityLevel: .balanced,
            recognizesMultipleItems: false,
            isHighlightingEnabled: true
        )
        scanner.delegate = self
        scanner.navigationItem.leftBarButtonItem = UIBarButtonItem(
            systemItem: .cancel,
            primaryAction: UIAction { [weak self] _ in self?.finish(.cancelled) }
        )
        let navigation = UINavigationController(rootViewController: scanner)
        navigation.presentationController?.delegate = self
        sheet = navigation
        host.present(navigation, animated: true) {
            do {
                try scanner.startScanning()
            } catch {
                self.finish(.failed)
            }
        }
    }

    func dataScanner(
        _ dataScanner: DataScannerViewController,
        didAdd addedItems: [RecognizedItem],
        allItems: [RecognizedItem]
    ) {
        for item in addedItems {
            if case .barcode(let code) = item, let text = code.payloadStringValue {
                finish(.text, text)
                return
            }
        }
    }

    func dataScanner(
        _ dataScanner: DataScannerViewController,
        becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable
    ) {
        finish(.unavailable)
    }

    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        finish(.cancelled)
    }

    func finish(_ status: ScanStatus, _ text: String? = nil) {
        guard !finished else { return }
        finished = true
        if ScanSession.current === self {
            ScanSession.current = nil
        }
        sheet?.dismiss(animated: true)
        if let text {
            text.withCString { callback(context, status.rawValue, $0) }
        } else {
            callback(context, status.rawValue, nil)
        }
    }
}

/// Presents the scanner and calls `callback` exactly once.
@_cdecl("yach_ios_scan")
public func yachScan(_ context: UnsafeMutableRawPointer?, _ callback: ScanCallback) {
    Task { @MainActor in
        ScanSession.current?.finish(.cancelled)
        let session = ScanSession(context: context, callback: callback)
        ScanSession.current = session
        session.start()
    }
}
