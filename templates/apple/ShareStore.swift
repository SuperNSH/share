import Foundation
import UniformTypeIdentifiers

struct ShareStore {
    let defaults: UserDefaults
    let folder: URL

    private static let most = 64
    private static let longestName = 120

    static func safeName(_ candidate: String) -> String {
        let last = candidate.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
        let banned: Set<UInt32> = [0x200E, 0x200F, 0x202A, 0x202B, 0x202C, 0x202D, 0x202E, 0x2066, 0x2067, 0x2068, 0x2069]
        let scalars = last.unicodeScalars.map { scalar -> Character in
            let value = scalar.value
            if value < 0x20 || (0x7F...0x9F).contains(value) || banned.contains(value) || "<>:\"|?*".unicodeScalars.contains(scalar) {
                return "_"
            }
            return Character(scalar)
        }
        let edges = CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: "."))
        let clean = String(scalars).trimmingCharacters(in: edges)
        var ending = (clean as NSString).pathExtension
        ending = ending.isEmpty || ending.utf8.count > 15 ? "" : "." + ending
        var stem = String(clean.dropLast(ending.count))
        while stem.utf8.count + ending.utf8.count > longestName { stem.removeLast() }
        let name = stem + ending
        return name.isEmpty ? "file" : name
    }

    func file(at source: URL, suggested: String?, type: UTType?) -> [String: Any]? {
        guard (try? source.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true else { return nil }
        var name = ShareStore.safeName(suggested ?? source.lastPathComponent)
        if (name as NSString).pathExtension.isEmpty, !source.pathExtension.isEmpty {
            name = ShareStore.safeName(name + "." + source.pathExtension)
        }
        let own = folder.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let target = own.appendingPathComponent(name)
        do {
            try FileManager.default.createDirectory(at: own, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: source, to: target)
        } catch {
            return nil
        }
        let known = type ?? UTType(filenameExtension: target.pathExtension)
        let mime = UTType(filenameExtension: target.pathExtension)?.preferredMIMEType
            ?? known?.preferredMIMEType ?? "application/octet-stream"
        let kind = known?.conforms(to: .image) == true ? "image" : known?.conforms(to: .movie) == true ? "video" : "file"
        return ["path": target.path, "type": kind, "mimeType": mime]
    }

    static func text(_ value: String) -> [String: Any]? {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return nil }
        let link = (trimmed.hasPrefix("https://") || trimmed.hasPrefix("http://"))
            && trimmed.rangeOfCharacter(from: .whitespacesAndNewlines) == nil
        return ["path": link ? trimmed : value, "type": link ? "url" : "text", "mimeType": "text/plain"]
    }

    func save(_ entries: [[String: Any]]) {
        if entries.isEmpty { return }
        let unread = defaults.array(forKey: "ShareKey") as? [[String: Any]] ?? []
        let kept = Array((unread + entries).suffix(ShareStore.most))
        prune(keeping: kept)
        defaults.set(kept, forKey: "ShareKey")
        defaults.synchronize()
    }

    private func prune(keeping entries: [[String: Any]]) {
        let named = Set(entries.compactMap { entry in
            (entry["path"] as? String).map { URL(fileURLWithPath: $0).deletingLastPathComponent().lastPathComponent }
        })
        let day = Date(timeIntervalSinceNow: -86_400)
        let keys: [URLResourceKey] = [.creationDateKey]
        let old = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: keys)) ?? []
        for entry in old where !named.contains(entry.lastPathComponent)
            && ((try? entry.resourceValues(forKeys: Set(keys)))?.creationDate ?? day) < day {
            try? FileManager.default.removeItem(at: entry)
        }
    }
}
