// Simple Pi IDE internal extension (SPI-044).
//
// Pi's RPC surface has no tree-navigation command: get_tree/get_entries are
// read-only, and moving the session leaf is only a supported operation through
// the extension API (ctx.navigateTree, documented in extensions.md). This
// extension exposes that supported operation as one internal command so the
// IDE can confirm a tree selection through Pi itself. It never touches
// session history files; cancellation and failures leave the branch unchanged.
export default function (pi) {
  pi.registerCommand("ide-tree-navigate", {
    description:
      "Simple Pi IDE internal: move the session tree leaf. Invoked as /ide-tree-navigate <entryId>.",
    handler: async (args, ctx) => {
      const target = args.trim();
      if (!target) {
        ctx.ui.notify(
          "ide-tree-navigate: no target entry id given; nothing changed",
          "error",
        );
        return;
      }
      try {
        const result = await ctx.navigateTree(target);
        if (result.cancelled) {
          ctx.ui.notify(
            "ide-tree-navigate: navigation was cancelled; nothing changed",
            "warning",
          );
        } else {
          ctx.ui.notify(`ide-tree-navigate: navigated to ${target}`, "info");
        }
      } catch (error) {
        ctx.ui.notify(
          `ide-tree-navigate: navigation failed; nothing changed (${
            error instanceof Error ? error.message : String(error)
          })`,
          "error",
        );
      }
    },
  });
}