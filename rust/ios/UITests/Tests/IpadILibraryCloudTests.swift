import SQLite3
import XCTest

/// iPad lane I (ENG-9448): the library, settings and Markie Cloud audit.
/// Drives the installed Markie RS with real touches and saves a screenshot
/// after each step to SPIKE_OUT, named `I-<test>-<step>`.
/// Coordinates are points on a 13-inch iPad Pro in portrait (1032 x 1376).
/// Each test starts from an empty library (see `freshLibrary`) and checks
/// what Markie saved by reading its registry database, as GPUI draws no
/// accessibility tree to query.
final class IpadILibraryCloudTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")

    func shot(_ name: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: URL(fileURLWithPath: out).appendingPathComponent("I-\(name).png"))
    }

    func log(_ line: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let url = URL(fileURLWithPath: out).appendingPathComponent("lane-i.log")
        let text = line + "\n"
        if let handle = try? FileHandle(forWritingTo: url) {
            handle.seekToEndOfFile(); handle.write(text.data(using: .utf8)!); try? handle.close()
        } else {
            try? text.write(to: url, atomically: true, encoding: .utf8)
        }
    }

    func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    func step(_ seconds: Double = 1.5) { Thread.sleep(forTimeInterval: seconds) }

    /// The app's data folder, from SPIKE_DOC (<data>/Documents/Markie/iPad-spike.md).
    var dataFolder: URL? {
        env["SPIKE_DOC"].map { URL(fileURLWithPath: $0).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent() }
    }

    func launch(_ args: [String] = [], extra: [String: String] = [:]) {
        app.terminate()
        app.launchArguments = args
        app.launchEnvironment = extra
        app.launch()
        step(4)
    }

    override func setUp() { continueAfterFailure = true }

    /// Markie's own database and settings, which hold the library.
    var support: URL? { dataFolder?.appendingPathComponent("Library/Application Support/Markie RS") }

    /// Quits Markie and removes its library, so the test does not depend on
    /// the tests before it. The documents themselves stay.
    func freshLibrary() {
        app.terminate()
        if let support { try? FileManager.default.removeItem(at: support) }
    }

    /// The rows `sql` returns from Markie's registry, each row's columns
    /// joined with "|".
    func query(_ sql: String) -> [String] {
        guard let path = support?.appendingPathComponent("registry.db").path else { return [] }
        var db: OpaquePointer?
        guard sqlite3_open_v2(path, &db, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK else { return [] }
        defer { sqlite3_close(db) }
        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { return [] }
        defer { sqlite3_finalize(stmt) }
        var rows: [String] = []
        while sqlite3_step(stmt) == SQLITE_ROW {
            let cols = (0..<sqlite3_column_count(stmt)).map { i in
                sqlite3_column_text(stmt, i).map { String(cString: $0) } ?? ""
            }
            rows.append(cols.joined(separator: "|"))
        }
        log("query \(sql) -> \(rows)")
        return rows
    }

    /// The folder `name` is in, or "" at the top level.
    func parentOf(_ name: String) -> String? {
        query("select coalesce(p.name, '') from folders f left join folders p on p.id = f.parent_id where f.name = '\(name)'").first
    }

    /// The Projects folder holding the file named `file`, if any.
    func folderHolding(_ file: String) -> String? {
        query("select f.name from folder_items i join folders f on f.id = i.folder_id where i.path like '%/\(file)'").first
    }

    /// The test runner's drag: a held press, so UIKit lifts the row, then a
    /// slow move and a hold over the target.
    func drag(_ from: (CGFloat, CGFloat), _ to: (CGFloat, CGFloat)) {
        at(from.0, from.1).press(forDuration: 1.2, thenDragTo: at(to.0, to.1), withVelocity: .slow, thenHoldForDuration: 1.0)
        step(2)
    }

    /// 4.P3: Projects by finger. A file goes into a folder, a folder into
    /// another folder, and a file back out to Unsorted, all by dragging.
    func testI1ProjectsDragByFinger() {
        guard let doc = env["SPIKE_DOC"] else { return XCTFail("SPIKE_DOC is not set") }
        let services = URL(fileURLWithPath: doc).deletingLastPathComponent().appendingPathComponent("iPad-services.md").path
        freshLibrary()
        launch([doc])
        launch([services])
        at(25, 231).tap()            // the library panel
        step()
        at(234, 136).tap()           // Projects
        step()
        at(177, 363).tap()           // New Folder, in the empty state
        step(2)
        app.typeText("Plans\n")       // "\n" is what the on-screen return key sends
        step()
        at(279, 186).tap()           // the new-folder button beside the search field
        step(2)
        app.typeText("Archive\n")       // "\n" is what the on-screen return key sends
        step()
        shot("1-1-two-folders")
        XCTAssertEqual(Set(query("select name from folders")), ["Plans", "Archive"])
        drag((130, 326), (130, 221)) // iPad-spike.md onto Plans
        shot("1-2-file-into-folder")
        XCTAssertEqual(folderHolding("iPad-spike.md"), "Plans", "the file went into Plans")
        // Plans (open, holding iPad-spike.md) onto Archive, below it.
        drag((130, 221), (130, 274))
        shot("1-3-folder-into-folder")
        XCTAssertEqual(parentOf("Plans"), "Archive", "Plans went into Archive")
        // iPad-spike.md, now inside Archive › Plans, back out onto Unsorted.
        drag((160, 274), (130, 306))
        shot("1-4-file-back-to-unsorted")
        XCTAssertNil(folderHolding("iPad-spike.md"), "the file is back in Unsorted")
    }

    /// Cloud on a scratch server (I_CLOUD, a localhost address, with a seeded
    /// account I_EMAIL and I_PASSWORD; scripts/ios-uitest-library-cloud.sh
    /// starts it). Sign in with a password, see the Cloud page, open a
    /// document someone shared, which lands in Markie's folder in Files,
    /// then sign out.
    func testI2CloudSignInAndSharedDocument() throws {
        guard let server = env["I_CLOUD"], let email = env["I_EMAIL"], let password = env["I_PASSWORD"],
              !server.isEmpty, !email.isEmpty, !password.isEmpty else {
            throw XCTSkip("no scratch Cloud server (I_CLOUD, I_EMAIL, I_PASSWORD)")
        }
        guard let data = dataFolder else { return XCTFail("SPIKE_DOC is not set") }
        let downloads = data.appendingPathComponent("Documents/Downloads")
        try? FileManager.default.removeItem(at: downloads)
        freshLibrary()
        launch([], extra: ["MARKIE_RS_CLOUD_SERVER": server])
        at(617, 792).tap()           // Skip for now, on the first-run welcome
        step()
        at(25, 1351).tap()           // the account button at the foot of the rail
        step()
        at(259, 904).tap()           // Use a password instead
        step()
        shot("2-0-password-form")
        at(515, 699).tap()
        step(1)
        app.typeText(email)
        // Tab, not a tap: the runner's taps can overtake its typing, so the
        // end of the email would land in the password field.
        app.typeKey(.tab, modifierFlags: [])
        app.typeText(password)
        step(0.5)
        shot("2-1-password")
        at(515, 795).tap()           // Sign in
        step(6)
        shot("2-2-signed-in")
        // A new process: the session is kept (in the Keychain).
        launch([], extra: ["MARKIE_RS_CLOUD_SERVER": server])
        at(25, 311).tap()            // the cloud in the rail
        step(5)
        at(677, 155).tap()           // Shared with me
        step(2)
        shot("2-3-cloud-page")
        at(184, 363).tap()           // the first card: the document Alice shared
        step(6)
        shot("2-4-shared-document-open")
        let landed = downloads.appendingPathComponent("Quarterly plan.md").path
        XCTAssertTrue(FileManager.default.fileExists(atPath: landed),
                      "the shared document landed in Markie's folder in Files, at \(landed)")
        // The open document raises the on-screen keyboard, which covers
        // the foot of the rail. Recent takes the focus off the editor.
        at(25, 191).tap()
        step(2)
        at(25, 1351).tap()           // the account button again
        step(2)
        shot("2-5-account")
        at(798, 620).tap()           // Sign out
        step(3)
        shot("2-6-signed-out")
    }

    /// Bring your documents on a first launch: Markie's own folder, named as
    /// the Files app names it and not locked, then Browse with the iPad's
    /// places at the top of the tree.
    func testI3BringDocumentsAndBrowse() {
        freshLibrary()
        launch([])
        shot("3-1-bring-your-documents")
        at(731, 792).tap()           // Bring in 1 folder
        step(3)
        let roots = query("select path from workspace_roots")
        XCTAssertTrue(roots.contains { $0.hasSuffix("/Documents") }, "Markie's Documents folder is in the library: \(roots)")
        at(25, 271).tap()            // Browse, in the rail
        step(3)
        shot("3-2-browse-this-ipad")
        at(130, 285).tap()           // the Markie folder in the tree
        step(2)
        shot("3-3-browse-folder")
    }

    /// Add Folder picks a folder from "On My iPad" (outside Markie's
    /// container). Markie keeps a bookmark for it, so the folder is still
    /// readable after Markie quits, and Browse lists it as a place of its own.
    func testI4AddFolderFromFiles() {
        freshLibrary()
        app.terminate()
        app.launchArguments = []
        app.launchEnvironment = ["MARKIE_UITEST_ACTIONS": "open-folder@2"]
        app.launch()
        step(6)
        shot("4-1-folder-picker")
        guard let onMyIPad = element("On My iPad") else { return XCTFail("the folder picker did not show On My iPad") }
        onMyIPad.tap()
        step(2)
        guard let folder = element("Field notes") else { return XCTFail("the seeded Field notes folder is not in On My iPad") }
        // The folder's icon sits just above its name; a tap on the name
        // alone does not open it.
        app.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: folder.frame.midX, dy: folder.frame.minY - 40)).tap()
        step(2)
        shot("4-2-field-notes")
        guard let open = element("Open") else { return XCTFail("the folder picker has no Open button") }
        open.tap()
        step(4)
        let roots = query("select path from workspace_roots")
        XCTAssertTrue(roots.contains { $0.hasSuffix("/Field notes") }, "Field notes is in the library: \(roots)")
        XCTAssertEqual(query("select count(*) from rs_bookmarks where path like '%/Field notes'"), ["1"],
                       "Markie kept a bookmark for the folder")
        // A new process reads the folder through the bookmark.
        launch([])
        at(617, 792).tap()           // Skip for now, if the first-run welcome shows
        step()
        at(25, 271).tap()            // Browse
        step(3)
        shot("4-3-browse-field-notes")
    }

    /// Waits for any element labelled `label`, in Markie or a system picker.
    func element(_ label: String, timeout: Double = 15) -> XCUIElement? {
        let match = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", label)).firstMatch
        return match.waitForExistence(timeout: timeout) ? match : nil
    }
}
