import { describe, expect, it } from "vitest";
import {
  allKinds,
  counts,
  extend,
  isSignificantRow,
  isStepRow,
  neighbour,
  progress,
  rowOf,
  room,
  rows,
  sections,
  sides,
  wholeFile,
  sortReviews,
  treeCompare,
  BIG_FILE,
  PREVIEW,
  preview,
  truncate,
} from "./display";
import { file, hunk, refactor, significant } from "./fixtures";

const paths = (list: ReturnType<typeof sections>) =>
  list.map((section) => [section.step?.title ?? null, section.files.map((f) => f.file.path)]);

const step = (title: string, files: string[], hunk_ids: string[] = []) => ({
  title,
  files,
  hunk_ids,
});

describe("order", () => {
  it("puts folders before files in the tree", () => {
    const names = ["z.rs", "src/b.rs", "a.rs", "src/sub/c.rs"];

    expect(names.sort(treeCompare)).toEqual(["src/sub/c.rs", "src/b.rs", "a.rs", "z.rs"]);
  });

  it("follows the reading order and appends the rest in tree order", () => {
    const files = [file("z.rs", [hunk("z")]), file("a.rs", [hunk("a")]), file("m.rs", [hunk("m")])];

    const list = sections(files, [step("Base", ["m.rs"])], "reading", false, allKinds);

    expect(paths(list)).toEqual([
      ["Base", ["m.rs"]],
      [null, ["a.rs", "z.rs"]],
    ]);
  });

  it("gives an explicitly listed hunk to its own step", () => {
    const files = [file("a.rs", [hunk("one"), hunk("two")])];
    const steps = [step("Files", ["a.rs"]), step("Logic", [], ["two"])];

    const list = sections(files, steps, "reading", false, allKinds);

    expect(list.map((s) => s.files[0].hunks.map((h) => h.id))).toEqual([["one"], ["two"]]);
  });

  it("ignores the steps in the tree", () => {
    const files = [file("b.rs", [hunk("b")]), file("a.rs", [hunk("a")])];

    const list = sections(files, [step("Base", ["b.rs"])], "tree", false, allKinds);

    expect(paths(list)).toEqual([[null, ["a.rs", "b.rs"]]]);
  });
});

describe("display rules", () => {
  const build = (files = [file("a.rs", [hunk("h")])], whitespace = false, groups = []) =>
    rows(sections(files, [], "tree", whitespace, allKinds), groups);

  it("expands significant and unexplained hunks", () => {
    const files = [file("a.rs", [hunk("s", significant()), hunk("u")])];

    expect(build(files).map((row) => row.type)).toEqual(["file", "hunk", "hunk"]);
  });

  it("flags an unverified refactor, and only that, for expansion", () => {
    const rowsOf = build([
      file("a.rs", [
        hunk("bad", refactor("Renamed", { status: "unverified" })),
        hunk("ok", refactor("Reformatted", { status: "format" })),
        hunk("plain", refactor("Other language", { status: "unsupported" })),
      ]),
    ]);
    expect(rowsOf.filter((row) => row.type === "refactor").map((row) => row.warning)).toEqual([
      true,
      false,
      false,
    ]);
  });

  it("warns for a group when any member is unverified", () => {
    const files = [
      file("a.rs", [
        hunk("1", refactor("Renamed", { status: "format" })),
        hunk("2", refactor("Renamed", { status: "unverified" })),
      ]),
    ];
    const result = rows(sections(files, [], "tree", false, allKinds), [
      { title: "Rename", hunk_ids: ["1", "2"] },
    ]);
    expect(result.find((row) => row.type === "refactor")).toMatchObject({ warning: true });
  });

  it("collapses a refactor hunk to its description", () => {
    const rowsOf = build([file("a.rs", [hunk("r", refactor("Renamed a to b"))])]);

    expect(rowsOf[1]).toMatchObject({ type: "refactor", title: "Renamed a to b", places: 1 });
  });

  it("shows a refactor group as one entry", () => {
    const files = [
      file("a.rs", [hunk("1", refactor()), hunk("2", significant())]),
      file("b.rs", [hunk("3", refactor())]),
    ];
    const groups = [{ title: "Rename send to deliver", hunk_ids: ["1", "2", "3"] }];

    const result = rows(sections(files, [], "tree", false, allKinds), groups);

    // The significant member stays in place, and `b.rs` needs no header of its own.
    expect(result.map((row) => row.type)).toEqual(["refactor", "file", "hunk"]);
    expect(result[0]).toMatchObject({ title: "Rename send to deliver", places: 2 });
    expect(rowOf(result, "3")).toBe(result[0].key);
  });

  it("hides whitespace-only hunks until asked", () => {
    const files = [file("a.rs", [{ ...hunk("w"), whitespace_only: true }])];

    expect(build(files)).toEqual([]);
    expect(build(files, true).map((row) => row.type)).toEqual(["file", "hunk"]);
    expect(counts(files, false).unexplained).toBe(0);
    expect(counts(files, true).unexplained).toBe(1);
  });

  it("collapses lock, generated and binary files to one line", () => {
    const files = [
      file("Cargo.lock", [hunk("l")], { noise: "lock" }),
      file("logo.png", [], { noise: "binary" }),
    ];

    expect(build(files).map((row) => row.type)).toEqual(["noise", "noise"]);
  });

  it("filters by kind", () => {
    const files = [
      file("a.rs", [hunk("s", significant()), hunk("r", refactor()), hunk("u")]),
      file("logo.png", [], { noise: "binary" }),
    ];

    const list = sections(files, [], "tree", false, { ...allKinds, refactor: false });

    expect(list[0].files.map((f) => f.hunks.map((h) => h.id))).toEqual([["s", "u"]]);
  });

  it("counts viewed significant hunks", () => {
    const files = [
      file("a.rs", [
        { ...hunk("1", significant()), viewed: true },
        hunk("2", significant()),
        { ...hunk("3", refactor()), viewed: true },
      ]),
    ];

    expect(progress(files, false)).toEqual({ viewed: 1, total: 2 });
  });
});

describe("sides", () => {
  it("rebuilds both sides and the changed ranges", () => {
    expect(sides(" a\n-b\n+c\n d\n+e\n")).toEqual({
      before: "a\nb\nd\n",
      after: "a\nc\nd\ne\n",
      changes: [
        { fromA: 2, toA: 4, fromB: 2, toB: 4 },
        { fromA: 6, toA: 6, fromB: 6, toB: 8 },
      ],
    });
  });
});

describe("sortReviews", () => {
  const r = (id: number, repo: string, state: string, updated_at: number) => ({
    id,
    repo,
    state,
    updated_at,
  });
  const list = [r(1, "b", "merged", 10), r(2, "a", "unread", 5), r(3, "a", "closed", 20)];
  const ids = (key: Parameters<typeof sortReviews>[1]) =>
    sortReviews(list, key).map((review) => review.id);

  it("orders by time, repository or state, and ties newest first", () => {
    expect(ids("time")).toEqual([3, 1, 2]);
    expect(ids("repo")).toEqual([3, 2, 1]);
    expect(ids("state")).toEqual([3, 1, 2]);
  });

  it("does not reorder its input", () => {
    sortReviews(list, "repo");
    expect(list.map((review) => review.id)).toEqual([1, 2, 3]);
  });
});

describe("neighbour", () => {
  const all = rows(
    sections(
      [file("a.rs", [hunk("1", significant()), hunk("2", refactor()), hunk("3", significant())])],
      [],
      "tree",
      false,
      allKinds,
    ),
    [],
  );
  const key = (id: string) => rowOf(all, id);
  const hunkId = (row: ReturnType<typeof neighbour>) =>
    row?.type === "hunk" ? row.hunk.id : undefined;

  it("steps over rows that are not significant, both ways", () => {
    expect(hunkId(neighbour(all, isSignificantRow, undefined, 1))).toBe("1");
    expect(hunkId(neighbour(all, isSignificantRow, key("1"), 1))).toBe("3");
    expect(hunkId(neighbour(all, isSignificantRow, key("3"), -1))).toBe("1");
  });

  it("stops at the ends", () => {
    expect(neighbour(all, isSignificantRow, key("3"), 1)).toBeUndefined();
    expect(neighbour(all, isSignificantRow, key("1"), -1)).toBeUndefined();
  });

  it("finds a step from a hunk in it", () => {
    const withSteps = rows(
      sections(
        [file("a.rs", [hunk("1", significant())]), file("b.rs", [hunk("2", significant())])],
        [
          { title: "One", files: ["a.rs"], hunk_ids: [] },
          { title: "Two", files: ["b.rs"], hunk_ids: [] },
        ],
        "reading",
        false,
        allKinds,
      ),
      [],
    );
    const first = rowOf(withSteps, "1");
    const next = neighbour(withSteps, isStepRow, first, 1);
    expect(next?.type === "step" && next.title).toBe("Two");
  });
});

describe("context around hunks", () => {
  const lines = Array.from({ length: 30 }, (_, i) => `l${i + 1}`);
  const hunk = (id: string, start: number, count: number, text: string) => ({
    id,
    old_start: start,
    old_lines: count,
    new_start: start,
    new_lines: count,
    text,
  });
  // Lines 10-11 and 20-21 changed (one line replaced by one).
  const hunks = [hunk("a", 10, 2, "-x\n+l10\n l11\n"), hunk("b", 20, 2, " l20\n-y\n+l21\n")];

  it("limits the room by the neighbours and the file ends", () => {
    expect(room(hunks, 0, {}, 30)).toEqual({ above: 9, below: 8 });
    expect(room(hunks, 1, {}, 30)).toEqual({ above: 8, below: 9 });
    expect(room(hunks, 0, { a: { above: 4, below: 5 }, b: { above: 3, below: 0 } }, 30)).toEqual({
      above: 5,
      below: 0,
    });
    expect(room(hunks, 1, {}, Infinity).below).toBe(Infinity);
  });

  it("adds unchanged lines on both sides", () => {
    const more = extend(hunks[0], lines, { above: 2, below: 1 });
    expect(more.text).toBe(" l8\n l9\n-x\n+l10\n l11\n l12\n");
    expect([more.new_start, more.new_lines, more.old_start, more.old_lines]).toEqual([8, 5, 8, 5]);
    expect(extend(hunks[0], lines)).toBe(hunks[0]);
    expect(extend(hunks[0], lines, { above: 99, below: 99 }).new_start).toBe(1);
    expect(extend(hunks[1], lines, { above: 0, below: 99 }).new_lines).toBe(11);
  });

  it("shows a deletion where it happened", () => {
    const gone = { ...hunk("c", 5, 1, "-x\n"), new_start: 4, new_lines: 0 };
    const more = extend(gone, lines, { above: 1, below: 1 });
    expect(more.text).toBe(" l4\n-x\n l5\n");
    expect([more.new_start, more.new_lines]).toEqual([4, 2]);
  });

  it("fills every gap for the whole file", () => {
    expect(wholeFile(hunks, 30)).toEqual({ a: { above: 9, below: 0 }, b: { above: 8, below: 9 } });
  });
});

describe("big files", () => {
  const lines = (id: string, count: number) => ({ id, text: "+x\n".repeat(count) });

  it("shows a file up to the limit in full", () => {
    expect(preview([lines("a", BIG_FILE)])).toEqual({});
  });

  it("cuts the hunks after the preview", () => {
    const hunks = [lines("a", 150), lines("b", 150), lines("c", 150)];

    expect(preview(hunks)).toEqual({ b: PREVIEW - 150, c: 0 });
  });

  it("recounts the lines of a truncated hunk", () => {
    const hunk = { id: "a", old_start: 1, old_lines: 2, new_start: 1, new_lines: 2, text: " a\n-b\n+c\n" };

    expect(truncate(hunk, 2)).toMatchObject({ text: " a\n-b\n", old_lines: 2, new_lines: 1 });
  });
});
