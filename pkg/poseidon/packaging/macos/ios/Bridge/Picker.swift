import PhotosUI
import UIKit
import UniformTypeIdentifiers

/// Receives the pick result once: context, status, name, MIME type, bytes, byte count.
public typealias PickCallback = @convention(c) (
    UnsafeMutableRawPointer?, Int32, UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<UInt8>?, Int
) -> Void

private enum PickStatus: Int32 {
    case picked = 0
    case cancelled = 1
    case tooLarge = 2
    case notImage = 3
    case failed = 4
}

private let pickLimit = 4 * 1024 * 1024

/// The system picker runs out of process; Yach reads only the image the user chose.
@MainActor
private final class PickSession: NSObject, PHPickerViewControllerDelegate,
    UIAdaptivePresentationControllerDelegate
{
    static var current: PickSession?

    private let context: UnsafeMutableRawPointer?
    private let callback: PickCallback
    private var finished = false

    init(context: UnsafeMutableRawPointer?, callback: PickCallback) {
        self.context = context
        self.callback = callback
    }

    func start() {
        guard let host = topViewController() else {
            finish(.failed)
            return
        }
        var configuration = PHPickerConfiguration()
        configuration.filter = .images
        configuration.selectionLimit = 1
        configuration.preferredAssetRepresentationMode = .compatible
        let picker = PHPickerViewController(configuration: configuration)
        picker.delegate = self
        picker.presentationController?.delegate = self
        host.present(picker, animated: true)
    }

    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        picker.dismiss(animated: true)
        guard let provider = results.first?.itemProvider else {
            finish(.cancelled)
            return
        }
        // Prefer the formats agents accept; photos stored as HEIC also offer JPEG.
        let preferred: [UTType] = [.png, .gif, .webP, .jpeg]
        let type =
            preferred.first { provider.hasItemConformingToTypeIdentifier($0.identifier) }
            ?? provider.registeredTypeIdentifiers
                .compactMap { UTType($0) }
                .first { $0.conforms(to: .image) }
        guard let type else {
            finish(.notImage)
            return
        }
        var name = provider.suggestedName ?? "image"
        if let suffix = type.preferredFilenameExtension {
            name += "." + suffix
        }
        let mime = type.preferredMIMEType ?? "image/jpeg"
        provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, _ in
            Task { @MainActor in
                guard let data, !data.isEmpty else {
                    self.finish(.failed)
                    return
                }
                guard data.count <= pickLimit else {
                    self.finish(.tooLarge)
                    return
                }
                self.finish(.picked, name: name, mime: mime, data: data)
            }
        }
    }

    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        finish(.cancelled)
    }

    func finish(_ status: PickStatus, name: String = "", mime: String = "", data: Data = Data()) {
        guard !finished else { return }
        finished = true
        if PickSession.current === self {
            PickSession.current = nil
        }
        guard status == .picked else {
            callback(context, status.rawValue, nil, nil, nil, 0)
            return
        }
        name.withCString { name in
            mime.withCString { mime in
                data.withUnsafeBytes { bytes in
                    callback(
                        context, status.rawValue, name, mime,
                        bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
                }
            }
        }
    }
}

/// Presents the image picker and calls `callback` exactly once.
@_cdecl("yach_ios_pick_image")
public func yachPickImage(_ context: UnsafeMutableRawPointer?, _ callback: PickCallback) {
    Task { @MainActor in
        PickSession.current?.finish(.cancelled)
        let session = PickSession(context: context, callback: callback)
        PickSession.current = session
        session.start()
    }
}
