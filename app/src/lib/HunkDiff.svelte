<script lang="ts">
  import { Change, MergeView, unifiedMergeView } from "@codemirror/merge";
  import { EditorState } from "@codemirror/state";
  import { EditorView, lineNumbers } from "@codemirror/view";
  import { sides } from "./display";
  import type { Hunk } from "./reviews";

  interface Props {
    hunk: Omit<Hunk, "annotation" | "viewed">;
    split: boolean;
  }
  let { hunk, split }: Props = $props();

  /** Also the height of the empty last line that is cut off. */
  const LINE = 18;

  const theme = EditorView.theme({
    "&": { fontSize: "12px" },
    ".cm-content": { padding: "0" },
    ".cm-scroller": { lineHeight: `${LINE}px` },
    // Follows the light or dark scheme of the app.
    ".cm-gutters": { backgroundColor: "transparent", color: "#888", border: "none" },
  });

  /** `count` lines numbered from `first`; the empty one after them has no number. */
  const extensions = (first: number, count: number) => [
    EditorState.readOnly.of(true),
    EditorView.editable.of(false),
    lineNumbers({ formatNumber: (line) => (line > count ? "" : String(line + first - 1)) }),
    theme,
  ];

  /** The editor exists only while it is near the screen, so that large diffs stay fast. */
  function diff(node: HTMLElement) {
    let destroy: (() => void) | undefined;
    const create = () => {
      const { before, after, changes } = sides(hunk.text);
      // The core's line diff is shown as is, so that it matches the hunk IDs and annotations.
      const diffConfig = {
        override: () => changes.map((c) => new Change(c.fromA, c.toA, c.fromB, c.toB)),
      };
      node.replaceChildren();
      node.style.height = "";
      const view = split
        ? new MergeView({
            a: { doc: before, extensions: extensions(hunk.old_start, hunk.old_lines) },
            b: { doc: after, extensions: extensions(hunk.new_start, hunk.new_lines) },
            diffConfig,
            parent: node,
          })
        : new EditorView({
            doc: after,
            extensions: [
              ...extensions(hunk.new_start, hunk.new_lines),
              unifiedMergeView({ original: before, mergeControls: false, diffConfig }),
            ],
            parent: node,
          });
      destroy = () => {
        view.destroy();
        destroy = undefined;
      };
    };

    if (typeof IntersectionObserver === "undefined") {
      create();
      return () => destroy?.();
    }
    node.style.height = `${hunk.text.split("\n").length * LINE}px`;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.at(-1)!.isIntersecting) {
          if (!destroy) create();
        } else if (destroy) {
          // The same height, so that nothing below moves.
          node.style.height = `${node.offsetHeight}px`;
          destroy();
          node.replaceChildren();
        }
      },
      // The margin only reaches beyond the pane if the pane is the root.
      { root: node.closest(".diffs"), rootMargin: "600px" },
    );
    observer.observe(node);
    return () => {
      observer.disconnect();
      destroy?.();
    };
  }
</script>

<div class="clip">
  {#key split}
    <div class="diff" style:margin-bottom="-{LINE}px" {@attach diff}></div>
  {/key}
</div>

<style>
  .clip {
    overflow: hidden;
    min-width: 0;
  }
</style>
