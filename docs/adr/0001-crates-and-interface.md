# 0001 Three crates and Nativyra as a path dependency

Accepted, December 2026.

The engine must be testable without a window and all unsafe code should be in one reviewable place. One crate would allow neither to be enforced. Finer crates would add manifests and public interfaces without another user.

Nativyra is the only user interface framework. It is developed together with Diskara, so it is a Cargo path dependency on a sibling checkout. `nativyra.rev` names the commit that passed all tests. CI and releases use exactly that commit.

Missing controls are added to Nativyra when they are useful for any application. Drawn content, tables, menus, panels, scroll bars, key modifiers, drops and accessible values were added this way. Bugs found here are fixed there with a regression test.

Consequence: building needs both repositories next to each other. While Nativyra is not public, CI needs a read token.
