import Foundation
import UniformTypeIdentifiers

#if os(iOS)
import UIKit
typealias HostViewController = UIViewController
#else
import AppKit
typealias HostViewController = NSViewController
#endif

@objc(ShareViewController)
final class ShareViewController: HostViewController {
    private var started = false
    private var finished = false

    #if os(macOS)
    override func loadView() {
        view = NSView(frame: .zero)
    }

    override func viewDidAppear() {
        super.viewDidAppear()
        start()
    }
    #else
    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        start()
    }
    #endif

    private func start() {
        if started { return }
        started = true
        Task { @MainActor in
            await collect()
            finish()
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 30) { self.finish() }
    }

    private func finish() {
        if finished { return }
        finished = true
        extensionContext?.completeRequest(returningItems: nil)
    }

    private func collect() async {
        guard let group = Bundle.main.object(forInfoDictionaryKey: "AppGroupId") as? String,
              let defaults = UserDefaults(suiteName: group),
              let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)
        else { return }
        let store = ShareStore(defaults: defaults, folder: container.appendingPathComponent("Shared", isDirectory: true))
        var entries: [[String: Any]] = []
        for case let item as NSExtensionItem in extensionContext?.inputItems ?? [] {
            var found: [[String: Any]] = []
            for provider in item.attachments ?? [] {
                if let entry = await read(provider, into: store) { found.append(entry) }
            }
            let caption = item.attributedContentText?.string ?? ""
            if found.isEmpty {
                if let entry = ShareStore.text(caption) { found.append(entry) }
            } else if !caption.isEmpty {
                found = found.map { entry in
                    if entry["path"] as? String == caption { return entry }
                    return entry.merging(["message": caption]) { current, _ in current }
                }
            }
            entries += found
        }
        store.save(entries)
    }

    private func read(_ provider: NSItemProvider, into store: ShareStore) async -> [String: Any]? {
        let has = { (type: UTType) in provider.hasItemConformingToTypeIdentifier(type.identifier) }
        if has(.fileURL), let url = await value(provider, .fileURL) as? URL {
            return store.file(at: url, suggested: provider.suggestedName, type: nil)
        }
        for type in [UTType.image, .movie, .audio, .pdf] where has(type) {
            return await copy(provider, type, into: store)
        }
        if has(.url), let url = await value(provider, .url) as? URL {
            return url.isFileURL
                ? store.file(at: url, suggested: provider.suggestedName, type: nil)
                : ShareStore.text(url.absoluteString)
        }
        if has(.plainText) {
            let text = await value(provider, .plainText)
            if let text = text as? String { return ShareStore.text(text) }
            if let data = text as? Data { return ShareStore.text(String(decoding: data, as: UTF8.self)) }
        }
        return has(.data) ? await copy(provider, .data, into: store) : nil
    }

    private func value(_ provider: NSItemProvider, _ type: UTType) async -> Any? {
        await withCheckedContinuation { continuation in
            provider.loadItem(forTypeIdentifier: type.identifier, options: nil) { value, _ in
                continuation.resume(returning: value as Any?)
            }
        }
    }

    private func copy(_ provider: NSItemProvider, _ type: UTType, into store: ShareStore) async -> [String: Any]? {
        let suggested = provider.suggestedName
        return await withCheckedContinuation { continuation in
            _ = provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, _ in
                // why: the system deletes this file as soon as the handler returns.
                let entry = url.flatMap { store.file(at: $0, suggested: suggested, type: type == .data ? nil : type) }
                continuation.resume(returning: entry)
            }
        }
    }
}
