# Architecture notes

- `app.rs`: application orchestration, state and worker channel
- `state.rs`: UI-facing file and bookmark data types
- `filesystem/`: filesystem enumeration and size formatting; independent of egui
- `navigation/`: path breadcrumb decomposition
- `ui/`: rendering and theme
- `platform/windows/`: shell hand-off for opening paths (platform boundary)

Directory enumeration is deliberately non-recursive and performed on a worker thread. Results are accepted only if they match the currently navigated directory, so a late response from a previous navigation cannot replace the active listing.
