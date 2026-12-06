# Architecture

    main.rs        window setup, panic hook
    app.rs         YileApp: per-frame plumbing, keyboard, drag and drop, and `exec(Cmd)` (every action lives here once)
    cmd.rs         Cmd enum + drag state; widgets only push Cmds while drawing
    model/         pure logic, unit-tested: FileEntry, natural sort, grouping, Listing (filter+sort+group)
    workspace/     Pane (one folder view: scan state, selection, history), Tab, Workspace
    files/         scan (worker thread, chunked), watch (notify), ops (portable copy/move), naming
    nav/           history, breadcrumbs, drive_key
    platform/      windows_impl.rs (Shell, OLE, clipboard, drives) / generic.rs (fallback so it builds on Linux)
    ui/            pane_view (virtualised rows, the heart), toolbar+pathbar, tabs, sidebar, menus, dialogs, icons

Rules of thumb: UI code never touches the filesystem except the cheap breadcrumb sub-folder listing; every
blocking thing (scan, file ops, drive info) runs on a worker thread and wakes the UI with a repaint.
