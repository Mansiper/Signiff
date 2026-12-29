/** Display rules of the plan: what is ordered, collapsed, highlighted and hidden. */
import type { DiffFile, Group, Hunk, Step } from "./reviews";

export type Kind = "significant" | "refactor" | "unexplained";
export type Filters = Record<Kind, boolean>;
export type Order = "reading" | "tree";

export const allKinds: Filters = { significant: true, refactor: true, unexplained: true };

export const kindOf = (hunk: Hunk): Kind => hunk.annotation?.kind ?? "unexplained";

/** A refactor claim that could not be confirmed: its code is shown, with a warning. */
export const isUnverified = (hunk: Hunk) =>
  kindOf(hunk) === "refactor" && hunk.annotation?.verification?.status === "unverified";

export const isShown = (hunk: Hunk, showWhitespace: boolean) =>
  showWhitespace || !hunk.whitespace_only;

export function counts(files: DiffFile[], showWhitespace: boolean): Record<Kind, number> {
  const result = { significant: 0, refactor: 0, unexplained: 0 };
  for (const file of files) {
    for (const hunk of file.hunks) {
      if (isShown(hunk, showWhitespace)) result[kindOf(hunk)] += 1;
    }
  }
  return result;
}

export function progress(files: DiffFile[], showWhitespace: boolean) {
  const significant = files
    .flatMap((file) => file.hunks)
    .filter((hunk) => isShown(hunk, showWhitespace) && kindOf(hunk) === "significant");
  return { viewed: significant.filter((hunk) => hunk.viewed).length, total: significant.length };
}

/** Folders before files at every level, then by name. */
export function treeCompare(a: string, b: string): number {
  const left = a.split("/");
  const right = b.split("/");
  for (let i = 0; ; i++) {
    const isFolder = i < left.length - 1;
    if (isFolder !== i < right.length - 1) return isFolder ? -1 : 1;
    if (left[i] !== right[i]) return left[i] < right[i] ? -1 : 1;
    if (!isFolder) return 0;
  }
}

export interface FileEntry {
  file: DiffFile;
  /** The hunks of this entry that pass the whitespace toggle and the filters. */
  hunks: Hunk[];
}

export interface Section {
  /** `null` for the tree, and for what the reading order does not list. */
  step: { title: string; number: number } | null;
  files: FileEntry[];
}

/** The files and hunks in the order of the chosen view. */
export function sections(
  files: DiffFile[],
  steps: Step[],
  order: Order,
  showWhitespace: boolean,
  filters: Filters,
): Section[] {
  const unfiltered = filters.significant && filters.refactor && filters.unexplained;
  const shown = (hunk: Hunk) => isShown(hunk, showWhitespace) && filters[kindOf(hunk)];
  const sorted = [...files].sort((a, b) => treeCompare(a.path, b.path));

  // An explicit hunk beats a listed file, whichever step comes first.
  const owner = new Map<string, number>();
  steps.forEach((step, index) => {
    for (const id of step.hunk_ids) if (!owner.has(id)) owner.set(id, index);
  });
  const fileOwner = new Map<string, number>();
  steps.forEach((step, index) => {
    for (const path of step.files) if (!fileOwner.has(path)) fileOwner.set(path, index);
  });

  const buckets = order === "reading" ? steps.length : 0;
  const result: Section[] = Array.from({ length: buckets + 1 }, (_, index) => ({
    step:
      index < buckets
        ? { title: steps[index].title, number: index + 1 }
        : null,
    files: [],
  }));
  const bucketOf = (index: number | undefined) =>
    index === undefined || index >= buckets ? buckets : index;

  for (let index = 0; index <= buckets; index++) {
    const listed = index < buckets ? steps[index].files : [];
    // Listed files in the agent's order, then those that only contribute hunks.
    const ordered = [
      ...listed.flatMap((path) => sorted.filter((file) => file.path === path)),
      ...sorted.filter((file) => !listed.includes(file.path)),
    ];
    for (const file of ordered) {
      if (file.hunks.length === 0) {
        // Binary files and pure renames have only their file line.
        if (unfiltered && bucketOf(fileOwner.get(file.path)) === index) {
          result[index].files.push({ file, hunks: [] });
        }
        continue;
      }
      const hunks = file.hunks.filter(
        (hunk) =>
          shown(hunk) && bucketOf(owner.get(hunk.id) ?? fileOwner.get(file.path)) === index,
      );
      if (hunks.length > 0) result[index].files.push({ file, hunks });
    }
  }
  return result.filter((section) => section.files.length > 0);
}

export interface Member {
  file: DiffFile;
  hunk: Hunk;
}

export type Row =
  | { type: "step"; key: string; title: string | null; number?: number }
  | { type: "file"; key: string; file: DiffFile }
  | { type: "noise"; key: string; file: DiffFile; hunks: Hunk[] }
  | {
      type: "refactor";
      key: string;
      title: string;
      places: number;
      members: Member[];
      /** Some member is unverified: expanded, with a warning. */
      warning: boolean;
    }
  | { type: "hunk"; key: string; file: DiffFile; hunk: Hunk };

/** The diff pane, top to bottom. A refactor group is one row where its first hunk is. */
export function rows(list: Section[], groups: Group[]): Row[] {
  const members = new Map<string, Member>();
  for (const section of list) {
    for (const { file, hunks } of section.files) {
      // Noisy files stay one line per file, whatever their hunks are.
      if (file.noise) continue;
      for (const hunk of hunks) members.set(hunk.id, { file, hunk });
    }
  }
  const groupOf = new Map<string, number>();
  groups.forEach((group, index) => {
    for (const id of group.hunk_ids) {
      const member = members.get(id);
      if (member && kindOf(member.hunk) === "refactor" && !groupOf.has(id)) groupOf.set(id, index);
    }
  });

  const result: Row[] = [];
  const placed = new Set<number>();
  const reading = list.some((section) => section.step);
  list.forEach((section, sectionIndex) => {
    if (reading) {
      const { title = null, number } = section.step ?? {};
      result.push({ type: "step", key: `step-${sectionIndex}`, title, number });
    }
    for (const { file, hunks } of section.files) {
      const fileKey = `${sectionIndex}:${file.path}`;
      if (file.noise || hunks.length === 0) {
        result.push({ type: "noise", key: `noise-${fileKey}`, file, hunks });
        continue;
      }
      let headed = false;
      const head = () => {
        if (!headed) result.push({ type: "file", key: `file-${fileKey}`, file });
        headed = true;
      };
      for (const hunk of hunks) {
        const group = groupOf.get(hunk.id);
        if (group !== undefined) {
          if (placed.has(group)) continue;
          placed.add(group);
          const grouped = [...groupOf]
            .filter(([, index]) => index === group)
            .map(([id]) => members.get(id)!);
          result.push({
            type: "refactor",
            key: `group-${group}`,
            title: groups[group].title,
            places: grouped.length,
            members: grouped,
            warning: grouped.some((member) => isUnverified(member.hunk)),
          });
          continue;
        }
        head();
        if (kindOf(hunk) === "refactor") {
          result.push({
            type: "refactor",
            key: hunk.id,
            title: hunk.annotation!.what,
            places: 1,
            members: [{ file, hunk }],
            warning: isUnverified(hunk),
          });
        } else {
          result.push({ type: "hunk", key: hunk.id, file, hunk });
        }
      }
    }
  });
  return result;
}

/** The key of the row that contains a hunk, to scroll to it. */
export function rowOf(list: Row[], hunkId: string): string | undefined {
  return list.find((row) => {
    if (row.type === "hunk") return row.hunk.id === hunkId;
    if (row.type === "refactor") return row.members.some((m) => m.hunk.id === hunkId);
    return row.type === "noise" && row.hunks.some((h) => h.id === hunkId);
  })?.key;
}

/** The two sides of a hunk, and where they differ, for the merge view. */
export function sides(text: string) {
  let before = "";
  let after = "";
  const changes: { fromA: number; toA: number; fromB: number; toB: number }[] = [];
  let open: (typeof changes)[number] | undefined;
  for (const line of text.split("\n").slice(0, -1)) {
    const prefix = line[0];
    const body = `${line.slice(1)}\n`;
    if (prefix === " ") {
      open = undefined;
    } else if (!open) {
      open = { fromA: before.length, toA: before.length, fromB: after.length, toB: after.length };
      changes.push(open);
    }
    if (prefix !== "+") before += body;
    if (prefix !== "-") after += body;
    if (open && prefix === "-") open.toA = before.length;
    if (open && prefix === "+") open.toB = after.length;
  }
  return { before, after, changes };
}

export type SortKey = "time" | "repo" | "state";

/** The inbox list, ordered by time (newest first), repository (A–Z) or state (A–Z); ties newest first. */
export function sortReviews<T extends { id: number; repo: string; state: string; updated_at: number }>(
  reviews: T[],
  key: SortKey,
): T[] {
  const newest = (a: T, b: T) => b.updated_at - a.updated_at || b.id - a.id;
  const by = {
    time: () => 0,
    repo: (a: T, b: T) => a.repo.localeCompare(b.repo),
    state: (a: T, b: T) => a.state.localeCompare(b.state),
  }[key];
  return [...reviews].sort((a, b) => by(a, b) || newest(a, b));
}

/**
 * The next (1) or previous (-1) row after `current` that `wanted` accepts.
 * Without a current row, the first (or last) such row.
 */
export function neighbour(
  all: Row[],
  wanted: (row: Row) => boolean,
  current: string | undefined,
  direction: 1 | -1,
): Row | undefined {
  const at = all.findIndex((row) => row.key === current);
  const candidates = all.map((row, index) => ({ row, index })).filter(({ row }) => wanted(row));
  const found =
    direction === 1
      ? candidates.find(({ index }) => index > at)
      : candidates.filter(({ index }) => at === -1 || index < at).at(-1);
  return found?.row;
}

export const isSignificantRow = (row: Row) =>
  row.type === "hunk" && row.hunk.annotation?.kind === "significant";
export const isStepRow = (row: Row) => row.type === "step";

/** Lines of context the user asked for around a hunk, beyond what the diff shows. */
export interface More {
  above: number;
  below: number;
}

interface Range {
  id: string;
  old_start: number;
  old_lines: number;
  new_start: number;
  new_lines: number;
}

// A hunk without new (or old) lines has the line before it as its start.
const first = (start: number, lines: number) => (lines > 0 ? start : start + 1);
const newTop = (h: Range) => first(h.new_start, h.new_lines);
const newBottom = (h: Range) => newTop(h) + h.new_lines - 1;

/** The first and last line of the new file that the hunk shows. */
export const bounds = (h: Range) => ({ top: newTop(h), bottom: newBottom(h) });

/** How many lines can still be shown above and below hunk `i` of a file (hunks in file order).
 *  `total` is the length of the file, or `Infinity` while it is not known. */
export function room(hunks: Range[], i: number, more: Record<string, More>, total: number): More {
  const at = (index: number) => more[hunks[index].id] ?? { above: 0, below: 0 };
  const hunk = hunks[i];
  const above =
    newTop(hunk) -
    1 -
    (i > 0 ? newBottom(hunks[i - 1]) + at(i - 1).below : 0) -
    at(i).above;
  const below =
    (i < hunks.length - 1 ? newTop(hunks[i + 1]) - at(i + 1).above - 1 : total) -
    newBottom(hunk) -
    at(i).below;
  return { above: Math.max(0, above), below: Math.max(0, below) };
}

/** What shows the whole file: every gap filled, and the start and end of the file. */
export function wholeFile(hunks: Range[], total: number): Record<string, More> {
  const result: Record<string, More> = {};
  hunks.forEach((hunk, i) => {
    const before = i > 0 ? newBottom(hunks[i - 1]) : 0;
    const below = i === hunks.length - 1 ? Math.max(0, total - newBottom(hunk)) : 0;
    result[hunk.id] = { above: Math.max(0, newTop(hunk) - 1 - before), below };
  });
  return result;
}

/** The hunk with unchanged lines of the file added above and below it. `lines` is the file as
 *  it is at the head, so the extra lines are the same on both sides. */
export function extend<T extends Range & { text: string }>(hunk: T, lines: string[], more?: More): T {
  const above = Math.min(more?.above ?? 0, newTop(hunk) - 1);
  const below = Math.min(more?.below ?? 0, Math.max(0, lines.length - newBottom(hunk)));
  if (above <= 0 && below <= 0) return hunk;
  const top = newTop(hunk);
  const context = (from: number, to: number) =>
    lines
      .slice(from, to)
      .map((line) => ` ${line}\n`)
      .join("");
  return {
    ...hunk,
    text: context(top - 1 - above, top - 1) + hunk.text + context(newBottom(hunk), newBottom(hunk) + below),
    new_start: top - above,
    new_lines: hunk.new_lines + above + below,
    old_start: first(hunk.old_start, hunk.old_lines) - above,
    old_lines: hunk.old_lines + above + below,
  };
}

/** A file with more diff lines than this is shown only in part, until the user asks. */
export const BIG_FILE = 400;
/** How many diff lines of such a file are shown. */
export const PREVIEW = 200;

const lineCount = (text: string) => text.split("\n").length - 1;

/** For a file too big to show: how many lines of each hunk to show, only for the hunks that are
 *  cut (0 = none of its lines). Empty for a smaller file. */
export function preview(hunks: { id: string; text: string }[]): Record<string, number> {
  const result: Record<string, number> = {};
  if (hunks.reduce((total, hunk) => total + lineCount(hunk.text), 0) <= BIG_FILE) return result;
  let room = PREVIEW;
  for (const hunk of hunks) {
    const lines = lineCount(hunk.text);
    if (lines > room) result[hunk.id] = room;
    room = Math.max(0, room - lines);
  }
  return result;
}

/** The first `count` lines of a hunk. */
export function truncate<T extends Range & { text: string }>(hunk: T, count: number): T {
  const lines = hunk.text.split("\n").slice(0, -1);
  if (count >= lines.length) return hunk;
  const kept = lines.slice(0, count);
  return {
    ...hunk,
    text: kept.map((line) => `${line}\n`).join(""),
    old_lines: kept.filter((line) => line[0] !== "+").length,
    new_lines: kept.filter((line) => line[0] !== "-").length,
  };
}
