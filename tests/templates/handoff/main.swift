import Foundation

let folder = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("share-handoff", isDirectory: true)
try? FileManager.default.removeItem(at: folder)
try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)

func check(_ condition: Bool, _ what: String) {
    if !condition {
        print("failed: \(what)")
        exit(1)
    }
}

check(ShareStore.safeName("../../etc/passwd") == "passwd", "a path keeps its last name")
check(ShareStore.safeName("/a/b\\..\\evil.png") == "evil.png", "backslashes separate too")
check(ShareStore.safeName("..") == "file", "dots are not a name")
check(ShareStore.safeName("") == "file", "an empty name")
check(ShareStore.safeName("a\u{202e}gpj.exe") == "a_gpj.exe", "bidi overrides")
let long = ShareStore.safeName(String(repeating: "é", count: 400) + ".png")
check(long.utf8.count <= 120 && long.hasSuffix(".png"), "a long name keeps its extension")

let source = folder.appendingPathComponent("source.png")
try Data("bytes".utf8).write(to: source)
let suite = "dev.supernsh.share.handoff-test"
let defaults = UserDefaults(suiteName: suite)!
defaults.removePersistentDomain(forName: suite)
let store = ShareStore(defaults: defaults, folder: folder.appendingPathComponent("Shared", isDirectory: true))

let file = store.file(at: source, suggested: "../../My photo", type: nil)!
check((file["path"] as! String).hasPrefix(folder.path), "the copy stays in the folder")
check((file["path"] as! String).hasSuffix("/My photo.png"), "the copy takes the source's extension")
check(store.file(at: folder, suggested: nil, type: nil) == nil, "a folder is not a file")

store.save([file])
store.save([ShareStore.text("https://nsh.dev")!])
defaults.synchronize()
check((defaults.array(forKey: "ShareKey") ?? []).count == 2, "unread items are kept")
let pruneSuite = "dev.supernsh.share.prune-test"
let pruneDefaults = UserDefaults(suiteName: pruneSuite)!
pruneDefaults.removePersistentDomain(forName: pruneSuite)
let pruneStore = ShareStore(defaults: pruneDefaults, folder: folder.appendingPathComponent("Pruned", isDirectory: true))
let unreadFile = pruneStore.file(at: source, suggested: "unread.png", type: nil)!
let readFile = pruneStore.file(at: source, suggested: "read.png", type: nil)!
let old = Date(timeIntervalSinceNow: -2 * 86_400)
for entry in [unreadFile, readFile] {
    let own = URL(fileURLWithPath: entry["path"] as! String).deletingLastPathComponent()
    try FileManager.default.setAttributes([.creationDate: old], ofItemAtPath: own.path)
}
pruneStore.save([unreadFile])
pruneStore.save([ShareStore.text("later")!])
check(FileManager.default.fileExists(atPath: unreadFile["path"] as! String), "an unread file outlives a day")
check(!FileManager.default.fileExists(atPath: readFile["path"] as! String), "a read file is pruned after a day")
pruneDefaults.removePersistentDomain(forName: pruneSuite)
print("ok")
