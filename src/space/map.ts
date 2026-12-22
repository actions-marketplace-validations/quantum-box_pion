"use strict";

function required<T>(value: T | null | undefined, name: string): T {
  if (value == null) throw new Error("Missing " + name);
  return value;
}

function byId<K extends keyof HTMLElementTagNameMap>(id: string, tag: K): HTMLElementTagNameMap[K];
function byId(id: string, tag: string) {
  const el = required(document.getElementById(id), "#" + id);
  if (el.localName !== tag) throw new Error("Expected <" + tag + "> for #" + id);
  return el;
}

// The generator writes these records and the browser code into the same page.
function payload<K extends keyof SpacePayloads>(id: K): SpacePayloads[K] {
  return JSON.parse(byId(id, "script").textContent);
}

const elements = {
  group: byId("group", "select"),
  search: byId("search", "input"),
  crate: byId("crate", "select"),
  mode: byId("mode", "select"),
  kind: byId("kind", "select"),
  "structure-view": byId("structure-view", "select"),
  route: byId("route", "select"),
  "route-label": byId("route-label", "label"),
  legend: byId("legend", "div"),
  details: byId("details", "div"),
};
const {
  nodes,
  edges,
  changed_rust_paths = [],
  dependency_changes = null,
  insights,
  repository_prefix = "",
} = payload("workspace");
const groups = [...new Set(nodes.map((node) => node.group))].sort();
const colors = Object.fromEntries(
  groups.map((group, index) => [group, "hsl(" + ((205 + index * 137.5) % 360) + " 75% 73%)"])
);
const canvas = required(document.querySelector("canvas"), "map canvas");
const ctx = required(canvas.getContext("2d"), "2D drawing context");

interface Point3 {
  x: number;
  y: number;
  z: number;
}
interface Point {
  x: number;
  y: number;
}
interface Projection extends Point {
  distance: number;
  perspective: number;
}
type Project = (x: number, y: number, z: number) => Projection;
type HitPoint = Projection & { radius: number };
type IndexedPoint = Projection & { index: number };

interface DirectoryMark {
  path: string;
  parent?: DirectoryMark;
  layer?: { name: string; height: number; rank: number };
  depth: number;
  children: Map<string, DirectoryMark>;
  files: FileMark[];
  internal: number;
  external: number;
  size: number;
  cohesion: number | null;
  position: Position3D;
}
interface FileMark extends Site {
  crate: number;
  owner: DirectoryMark;
  label: string;
  position: Position3D;
  removed?: false;
}
type ChangeMark = FileMark | (Omit<FileMark, "line" | "crate" | "removed"> & { crate: null; removed: true });
type ChangeKind = "added" | "removed";
type FileEdge = [from: number, to: number, kind?: ChangeKind, count?: number];
interface ReviewEdge {
  a: Projection;
  b: Projection;
  source: ChangeMark;
  target: ChangeMark;
  change?: boolean;
  kind?: ChangeKind;
  count?: number;
}

interface SourceTarget extends Site {
  crate?: number;
}
interface DeclarationSite extends Site {
  name: string;
  kind: string;
}
interface CodeMark extends SourceTarget {
  label: string;
  text?: string;
  hops?: number;
}
type DeclaredMark = DeclarationSite & CodeMark;
type DependencyMark = CodeMark & { file: number };
type LocalEdge = [from: number, to: number, count?: number];
type CodeGraph =
  | {
      fileDependencies: true;
      root: DependencyMark;
      neighbors: DependencyMark[];
      connections: LocalEdge[];
      firstCount: number;
    }
  | {
      fileDependencies: false;
      path: string;
      root: CodeMark;
      neighbors: DeclaredMark[];
      symbol: null;
      total: number;
      indexed: false;
    }
  | {
      fileDependencies: false;
      path: string;
      root: CodeMark;
      neighbors: CodeMark[];
      symbol: DeclarationSite;
      total: number;
      indexed: boolean;
    };

type Panel = "details" | "source" | "plan";
type PointerFrame = Point & { distance: number };
interface Gesture {
  start: PointerFrame;
  previous: PointerFrame;
  moved: boolean;
  /** A right or middle button drag turns the view instead of moving it. */
  turn: boolean;
}

let selected: number | null = null;
let matches = new Set<number>();
let points: IndexedPoint[] = [];
let visiblePoints: (HitPoint & { index: number })[] = [];
let visibleFilePoints: (HitPoint & { file: ChangeMark; isChanged?: boolean })[] = [];
let visibleChangeCrates: (HitPoint & {
  index: number; count: number; top: number; bottom: number; stars: Map<number, Projection>;
})[] = [];
let visibleDirectories: (HitPoint & { entry: DirectoryMark })[] = [];
let visibleReviewEdges: ReviewEdge[] = [];
let visibleEdges: (CrateEdge | LocalEdge)[] = [];
let codeGraph: CodeGraph | null = null;
const DEFAULT_ZOOM = 110;
const initialCamera = { yaw: 15, pitch: 22, zoom: DEFAULT_ZOOM, panX: 0, panY: 0 };
const camera = { ...initialCamera };
let movingCamera = false;
let localZoom = 100;
const semanticReferences = payload("pion-references");
const semanticFiles = semanticReferences.files ?? [];
const fileIds = new Map(
  semanticFiles.map(([crate, path], id) => [nodes[crate].path.replace(/Cargo[.]toml$/, "") + path, id])
);
const semanticPaths = new Map(semanticFiles.map(([index, path], id) => [index + ":" + path, id]));
function indexedReferences(index: number | null, path: string, line: number) {
  const fileId = semanticPaths.get(index + ":" + path);
  if (fileId == null) return null;
  const matches = semanticReferences.definitions[fileId]?.[line];
  if (!matches) return null;
  return matches.map(([fileId, line]) => {
    const [crate, path] = semanticFiles[fileId];
    return {
      crate,
      path,
      line,
      label: nodes[crate].name + " · " + path + ":" + line,
      text: crate === sourceCrate ? sourceFiles[path]?.split("\n")[line - 1]?.trim() : "",
    };
  });
}
const codeBack = byId("code-back", "button");
const codeOpen = byId("open-code-graph", "button");

const dependencyButton = byId("file-dependencies", "button");
const sourceDependencyButton = byId("source-file-dependencies", "button");
const sourceMetrics = byId("source-metrics", "button");
const graphSource = byId("graph-source", "button");
const fileDependencies = semanticReferences.file_dependencies ?? {};
const indexedFiles = new Set(semanticReferences.indexed_files ?? []);
const fileDependents = new Map<number, Map<number, number>>();
for (const [from, targets] of Object.entries(fileDependencies)) {
  for (const [to, count] of Object.entries(targets)) {
    const file = Number(to);
    if (!fileDependents.has(file)) fileDependents.set(file, new Map());
    fileDependents.get(file)!.set(Number(from), count);
  }
}
function fileLocation(id: number) {
  const [crate, path] = semanticFiles[id];
  return { file: id, crate, path, line: 1, label: nodes[crate].name + " · " + path };
}
const architectureLayers = new Map([
  ["domain", { name: "Domain", height: 0.95, rank: 0 }],
  ["application", { name: "Application", height: 0.35, rank: 1 }],
  ["usecase", { name: "Application", height: 0.35, rank: 1 }],
  ["usecases", { name: "Application", height: 0.35, rank: 1 }],
  ["infrastructure", { name: "Infrastructure", height: -0.3, rank: 2 }],
  ["infra", { name: "Infrastructure", height: -0.3, rank: 2 }],
  ["presentation", { name: "Presentation", height: -0.75, rank: 2 }],
]);
function buildWorkspaceFileGraph() {
  const files: FileEntry[] = semanticFiles.length
    ? semanticFiles
    : Object.entries(sourcePayload).flatMap(([crate, files]) =>
        Object.keys(files).map((path): FileEntry => [Number(crate), path])
      );
  function makeDirectory(path: string, parent?: DirectoryMark): DirectoryMark {
    return {
      path,
      parent,
      depth: parent ? parent.depth + 1 : 0,
      children: new Map(),
      files: [],
      internal: 0,
      external: 0,
      size: 0,
      cohesion: null,
      position: [0, 0, 0],
    };
  }
  const root = makeDirectory(".");
  function directory(path: string[]) {
    return path.filter(Boolean).reduce((parent, segment) => {
      let child = parent.children.get(segment);
      if (!child) {
        child = makeDirectory(parent.path === "." ? segment : parent.path + "/" + segment, parent);
        child.layer = architectureLayers.get(segment.toLowerCase()) ?? parent.layer;
        parent.children.set(segment, child);
      }
      return child;
    }, root);
  }
  const crates = nodes.map(({ path }) => directory(path.split("/").slice(0, -1)));
  const marks = files.map(([crate, path]) => {
    const segments = path.split("/");
    const owner = directory([...nodes[crate].path.split("/").slice(0, -1), ...segments.slice(0, -1)]);
    const file: FileMark = {
      crate,
      path,
      line: 1,
      position: [0, 0, 0],
      label: nodes[crate].name + " · " + path,
      owner,
    };
    owner.files.push(file);
    return file;
  });
  const ancestors = marks.map(({ owner }) => {
    const chain = new Set<DirectoryMark>();
    for (let entry: DirectoryMark | undefined = owner; entry; entry = entry.parent) chain.add(entry);
    return chain;
  });
  const connections = Object.entries(fileDependencies).flatMap(([from, targets]) =>
    Object.keys(targets).map((to): [number, number] => [Number(from), Number(to)])
  );
  const reviewConnections: [number, number][] = [];
  for (const [from, to] of connections) {
    const source = ancestors[from];
    const target = ancestors[to];
    for (const entry of source) {
      if (target.has(entry)) entry.internal++;
      else entry.external++;
    }
    for (const entry of target) {
      if (!source.has(entry)) entry.external++;
    }
    const a = marks[from].owner.layer;
    const b = marks[to].owner.layer;
    if (a && b && a.rank < b.rank) reviewConnections.push([from, to]);
  }
  function countEntries(entry: DirectoryMark): number {
    entry.size = 1 + entry.files.length;
    for (const child of entry.children.values()) entry.size += countEntries(child);
    return entry.size;
  }
  countEntries(root);
  const directories: DirectoryMark[] = [];
  function layout(entry: DirectoryMark, left: number, right: number, front: number, back: number) {
    const x = (left + right) / 2;
    const z = (front + back) / 2;
    const y = (entry.layer?.height ?? -0.12) + Math.min(entry.depth, 12) * 0.065;
    const refs = entry.internal + entry.external;
    entry.cohesion = refs ? entry.internal / refs : null;
    entry.position = [x, y, z];
    directories.push(entry);
    const children = [...entry.children.values()].sort((a, b) => a.path.localeCompare(b.path));
    const entries = [...children, ...entry.files];
    const weights = entries.map((item) => Math.sqrt("size" in item ? item.size : 1));
    const total = weights.reduce((sum, weight) => sum + weight, 0);
    const splitX = right - left >= back - front;
    let cursor = splitX ? left : front;
    entries.forEach((item, index) => {
      const extent = ((splitX ? right - left : back - front) * weights[index]) / total;
      const end = cursor + extent;
      if ("children" in item) {
        if (splitX) layout(item, cursor, end, front, back);
        else layout(item, left, right, cursor, end);
      } else {
        const pull = (entry.cohesion ?? 0) * 0.32;
        const slot = (cursor + end) / 2;
        item.position = [splitX ? slot + (x - slot) * pull : x, y + 0.075, splitX ? z : slot + (z - slot) * pull];
      }
      cursor = end;
    });
  }
  layout(root, -3.4, 3.4, -2.5, 2.5);
  const changeMarks: ChangeMark[] = [...marks];
  const pathIds = new Map(
    marks.map((file, id) => [[...nodes[file.crate].path.split("/").slice(0, -1), file.path].join("/"), id])
  );
  const directoriesByPath = new Map(directories.map((entry) => [entry.path, entry]));
  function changeId(path: string) {
    const known = pathIds.get(path);
    if (known != null) return known;
    const segments = path.split("/");
    segments.pop();
    while (segments.length && !directoriesByPath.has(segments.join("/"))) segments.pop();
    const owner = directoriesByPath.get(segments.join("/")) ?? root;
    const id = changeMarks.length;
    const [x, y, z] = owner.position;
    const offset = 0.04 * ((id % 7) + 1);
    changeMarks.push({
      crate: null,
      path,
      label: path,
      owner,
      removed: true,
      position: [x + offset, y + 0.1, z - offset],
    });
    pathIds.set(path, id);
    return id;
  }
  const changed = new Set(
    changed_rust_paths.filter((path) => pathIds.has(path) || dependency_changes).map(changeId)
  );
  const deltas: FileEdge[] = [];
  const modifiedPairs = new Set<string>();
  for (const kind of ["added", "removed"] as const) {
    for (const [source, target, count] of dependency_changes?.[kind] ?? []) {
      const from = changeId(source);
      const to = changeId(target);
      deltas.push([from, to, kind, count]);
      modifiedPairs.add(from + ":" + to);
    }
  }
  const changeConnections = [
    ...connections.filter(
      ([from, to]) => (changed.has(from) || changed.has(to)) && !modifiedPairs.has(from + ":" + to)
    ),
    ...deltas,
  ];
  const affected = new Set([...changed, ...changeConnections.flatMap(([from, to]) => [from, to])]);
  const affectedCrates = new Set([...affected].map((id) => changeMarks[id].crate));
  for (const id of changed) changeFile.add(new Option(changeMarks[id].label, String(id)));
  const changedPerCrate = new Map<number, number>();
  for (const id of changed) {
    const { crate } = changeMarks[id];
    if (crate !== null) changedPerCrate.set(crate, (changedPerCrate.get(crate) ?? 0) + 1);
  }
  // Unchanged neighbours also have a galaxy and can be opened from the map.
  const listed = changed.size ? affectedCrates : new Set(marks.map((file) => file.crate));
  for (const crate of listed) {
    if (crate !== null && !changedPerCrate.has(crate)) changedPerCrate.set(crate, 0);
  }
  for (const [crate, count] of [...changedPerCrate].sort(([, a], [, b]) => b - a)) {
    const label = nodes[crate].name + (count ? "（変更 " + count + "）" : "");
    changeCrate.add(new Option(label, String(crate)));
  }
  return {
    marks,
    connections,
    reviewConnections,
    directories,
    cratePositions: crates.map((entry) => entry.position),
    changed,
    affected,
    affectedCrates,
    changeConnections,
    changeMarks,
    crateFiles: marks.reduce(
      (groups, file, id) => {
        groups[file.crate].push(id);
        return groups;
      },
      nodes.map((): number[] => [])
    ),
  };
}
function openFileDependencies(file: number, previousFile: number | null = null) {
  function links(id: number) {
    const outgoing = fileDependencies[id] ?? {};
    const incoming = fileDependents.get(id) ?? new Map<number, number>();
    return [...new Set([...Object.keys(outgoing).map(Number), ...incoming.keys()])].map((other) => [
      other,
      (outgoing[other] ?? 0) + (incoming.get(other) ?? 0),
    ]);
  }
  const direct = links(file).sort(
    ([a, countA], [b, countB]) =>
      Number(b === previousFile) - Number(a === previousFile) || countB - countA || a - b
  );
  const directIds = new Set(direct.map(([id]) => id));
  const first = direct.slice(0, 36);
  const second = new Map<number, number>();
  for (const [id] of first) {
    for (const [candidate, count] of links(id)) {
      if (candidate !== file && !directIds.has(candidate)) {
        second.set(candidate, (second.get(candidate) ?? 0) + count);
      }
    }
  }
  const outer = [...second].sort(([a, countA], [b, countB]) => countB - countA || a - b).slice(0, 44);
  const neighbors = [
    ...first.map(([id]) => ({ ...fileLocation(id), hops: 1 })),
    ...outer.map(([id]) => ({ ...fileLocation(id), hops: 2 })),
  ];
  const root = fileLocation(file);
  const marks = [root, ...neighbors];
  const indices = new Map(marks.map((item, index) => [item.file, index]));
  const connections = marks.flatMap((item, from) =>
    Object.entries(fileDependencies[item.file] ?? {})
      .filter(([id]) => indices.has(Number(id)))
      .map(([id, count]): LocalEdge => [from, indices.get(Number(id))!, count])
  );
  codeGraph = { fileDependencies: true, root, neighbors, connections, firstCount: first.length };
  setPanel(null);
  renderGraphMode();
}
function currentFileId() {
  const file = semanticPaths.get(sourceCrate + ":" + sourceUI["source-file"].value);
  return file != null && indexedFiles.has(file) ? file : undefined;
}
const sourceModules = new Map(insights?.quality.design.modules.map((module) => [module.path, module]));
function currentModule() {
  if (currentFileId() === undefined) return;
  return sourceModules.get(sourceUI["source-path"].textContent);
}
function cohesionColor(percent: number | null) {
  if (percent === null) return "#a2afc2";
  const low = [255, 101, 149], middle = [187, 151, 255], high = [56, 229, 222];
  const [a, b] = percent < 50 ? [low, middle] : [middle, high];
  const t = percent < 50 ? percent / 50 : (percent - 50) / 50;
  return "rgb(" + a.map((v, i) => Math.round(v + (b[i] - v) * t)).join(" ") + ")";
}

function cohesionText(module: DesignModule) {
  return "凝集度 " + (module.cohesion_percent === null ? "対象外" : module.cohesion_percent + "%");
}
function impactText(module: DesignModule) {
  return "波及 " + module.impact + (module.truncated ? "+" : "") + " ファイル";
}

dependencyButton.onclick = sourceDependencyButton.onclick = () => {
  const file = currentFileId();
  if (file != null) openFileDependencies(file);
};
graphSource.onclick = () => activateCodeNode(0);

function openCodeGraph(path: string, symbol: DeclarationSite | null = null) {
  if (!symbol) {
    const items = declarations.filter((item) => item.path === path);
    const neighbors = items.slice(0, 100).map((item) => ({ ...item, label: item.kind + " " + item.name }));
    codeGraph = {
      fileDependencies: false,
      path,
      symbol,
      root: { path, line: 1, label: path },
      neighbors,
      total: items.length,
      indexed: false,
    };
  } else {
    const root = { ...symbol, label: symbol.kind + " " + symbol.name };
    const indexed = indexedReferences(sourceCrate, path, symbol.line);
    const neighbors: CodeMark[] = indexed?.slice(0, 100) ?? [];
    let total = indexed?.length ?? 0;
    if (!indexed) {
      const keyword = new RegExp("\\b" + symbol.name + "\\b");
      const definitions = new Set(
        declarations.filter((item) => item.name === symbol.name).map((item) => item.path + ":" + item.line)
      );
      for (const [file, source] of Object.entries(sourceFiles)) {
        source.split("\n").forEach((text, index) => {
          const line = index + 1;
          if (!keyword.test(text) || definitions.has(file + ":" + line)) return;
          total++;
          if (neighbors.length < 100)
            neighbors.push({ path: file, line, label: file + ":" + line, text: text.trim() });
        });
      }
    }
    codeGraph = { fileDependencies: false, path, symbol, root, neighbors, total, indexed: indexed !== null };
  }
  setPanel(null);
  renderGraphMode();
}
function closeCodeGraph() {
  if (codeGraph && !codeGraph.fileDependencies && codeGraph.symbol) {
    openCodeGraph(codeGraph.path);
    return;
  }
  codeGraph = null;
  renderGraphMode();
}
codeBack.onclick = closeCodeGraph;
codeOpen.onclick = () => openCodeGraph(sourceUI["source-file"].value);
function depthLight(distance: number) {
  return Math.max(0.42, Math.min(1, 0.73 + distance * 0.19));
}
function labelFontSize(point: Projection, baseSize: number) {
  return Math.max(9, Math.min(21, baseSize * Math.pow(point.perspective, 1.25)));
}
function markerRadius(point: Projection, baseRadius: number) {
  return baseRadius * Math.pow(point.perspective, 1.6);
}
function drawMarker(point: Projection, radius: number, color: string, opacity: number, highlighted: boolean) {
  const { x, y } = point;
  const light = ctx.createRadialGradient(x - radius * 0.32, y - radius * 0.38, 0, x, y, radius);
  light.addColorStop(0, "#f5faff");
  light.addColorStop(0.45, color);
  light.addColorStop(1, "#28394e");
  ctx.globalAlpha = opacity;
  ctx.fillStyle = light;
  ctx.beginPath();
  ctx.arc(x, y, radius, 0, Math.PI * 2);
  ctx.fill();
  if (highlighted) {
    ctx.setLineDash([]);
    ctx.strokeStyle = color;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.arc(x, y, radius + 4, 0, Math.PI * 2);
    ctx.stroke();
  }
}
function drawDependencyArrow(from: Point, to: Point, color: string, inset: number) {
  const length = Math.hypot(to.x - from.x, to.y - from.y);
  if (length < inset + 8) return;
  const dx = (to.x - from.x) / length;
  const dy = (to.y - from.y) / length;
  const x = to.x - dx * inset;
  const y = to.y - dy * inset;
  ctx.save();
  ctx.globalAlpha = 0.9;
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.moveTo(x, y);
  ctx.lineTo(x - dx * 8 - dy * 4, y - dy * 8 + dx * 4);
  ctx.lineTo(x - dx * 8 + dy * 4, y - dy * 8 - dx * 4);
  ctx.fill();
  ctx.restore();
}
const changeSummary = byId("change-summary", "small");
const mapHelp = byId("map-help", "small");
const viewHelp = byId("view-help", "small");
const changeFile = byId("change-file", "select");
const changeFileLabel = byId("change-file-label", "label");
const changeEdge = byId("change-edge", "select");
const changeEdgeLabel = byId("change-edge-label", "label");
const changeCrate = byId("change-crate", "select");
const changeCrateLabel = byId("change-crate-label", "label");
changeFile.onchange = () => {
  const id = changeFile.value;
  if (id && changeCrate.value && workspaceFileGraph.changeMarks[Number(id)].crate !== Number(changeCrate.value))
    changeCrate.value = "";
  fitChangeView();
};
changeEdge.onchange = draw;
changeCrate.onchange = () => {
  changeFile.value = "";
  // Drilling into a galaxy selects the same crate in the explorer.
  if (changeCrate.value !== "") choose(Number(changeCrate.value));
  fitChangeView();
};
// The overview and the selected crate share the same file ids. In a clean
// checkout show all files without counting any of them as edits.
function buildChangeScope() {
  const single = changeFile.value !== "";
  const crate = changeCrate.value === "" ? null : Number(changeCrate.value);
  const onlyDeltas = changeEdge.value === "delta";
  const { changeMarks, marks, crateFiles } = workspaceFileGraph;
  let { changed } = workspaceFileGraph;
  if (single) changed = new Set([Number(changeFile.value)]);
  else if (crate !== null) changed = new Set([...changed].filter((id) => changeMarks[id].crate === crate));
  const focus = changed.size ? changed : new Set(crate === null ? marks.keys() : crateFiles[crate]);
  const edges: FileEdge[] = changed.size ? workspaceFileGraph.changeConnections : workspaceFileGraph.connections;
  const changeConnections = edges.filter(
    ([from, to, kind]) => (focus.has(from) || focus.has(to)) && (!onlyDeltas || kind)
  );
  const affected = new Set([...focus, ...changeConnections.flatMap(([from, to]) => [from, to])]);
  const affectedCrates = new Set([...affected].map((file) => changeMarks[file].crate));
  // A single file keeps the close-up dependency diagram for sparse changes.
  const space = (single ? workspaceFileGraph.changeConnections.length > DENSE_EDGES : affected.size > 0);
  const summary = space && !single && crate === null && [...affectedCrates].some((id) => id !== null);
  return { changeMarks, changed, affected, affectedCrates, changeConnections, summary, space, crate };
}
// This report is a snapshot. Camera movement cannot change the graph.
let cachedScope: (ReturnType<typeof buildChangeScope> & {
  key: string;
  overview?: ReturnType<typeof galaxySummary>;
}) | undefined;
function currentChangeScope() {
  const key = [changeCrate.value, changeFile.value, changeEdge.value].join("|");
  if (cachedScope?.key !== key) {
    const scope = buildChangeScope();
    cachedScope = { ...scope, key, overview: scope.summary ? galaxySummary(scope) : undefined };
  }
  return cachedScope;
}
// The overview shows a sky of galaxies, one per crate. Faint stars are
// the crate's files, bright stars its changed files. Crates that depend on each
// other a lot sit close together. Hovering a galaxy shows which way its
// dependencies flow and how many there are.
let hoveredGalaxy: number | null = null;
const GALAXY_FOCAL = 5.2;
const renderGalaxies = createGalaxyScene();
function galaxySummary(scope: ReturnType<typeof buildChangeScope>) {
  const { changeMarks: marks, changeConnections, changed, affectedCrates } = scope;
  const counts = new Map<number, number>();
  for (const id of changed) {
    const { crate } = marks[id];
    if (crate !== null) counts.set(crate, (counts.get(crate) ?? 0) + 1);
  }
  const crates = [...affectedCrates]
    .filter((crate): crate is number => crate !== null)
    .sort((a, b) => (counts.get(b) ?? 0) - (counts.get(a) ?? 0) || a - b);
  const inside = new Map<number, FileEdge[]>();
  const between = new Map<string, GalaxyLink>();
  for (const edge of changeConnections) {
    const [from, to] = edge;
    const [a, b] = [marks[from].crate, marks[to].crate];
    if (a === null || b === null) continue;
    if (a === b) {
      if (!inside.has(a)) inside.set(a, []);
      inside.get(a)!.push(edge);
      continue;
    }
    const link = between.get(a + ":" + b);
    if (link) link[2]++;
    else between.set(a + ":" + b, [a, b, 1]);
  }
  // A plain Cargo snapshot knows crate dependencies but has no file index.
  const links: GalaxyLink[] = semanticFiles.length ? [...between.values()] : edges
    .filter(([from, to, kinds]) => affectedCrates.has(from) && affectedCrates.has(to) && kinds.includes("normal"))
    .map(([from, to]) => [from, to, 1]);
  return { counts, crates, inside, links };
}
// A fixed pseudo-random sequence, so the sky looks the same on every frame.
function seeded(seed: number) {
  return () => {
    seed = (seed * 1664525 + 1013904223) % 4294967296;
    return seed / 4294967296;
  };
}
// Deep space behind the galaxy and constellation views: nebula clouds and
// distant stars, the same on every frame.
function paintBackdrop(ctx: CanvasRenderingContext2D, width: number, height: number) {
  ctx.globalAlpha = 1;
  ctx.fillStyle = "#03060f";
  ctx.fillRect(0, 0, width, height);
  const random = seeded(7);
  for (const [color, count] of [["#2a3d9e", 3], ["#5b2f9e", 2]] as const)
    for (let i = 0; i < count; i++) {
      const [x, y, r] = [random() * width, random() * height, (0.25 + random() * 0.3) * Math.max(width, height)];
      const cloud = ctx.createRadialGradient(x, y, 0, x, y, r);
      cloud.addColorStop(0, color);
      cloud.addColorStop(1, "transparent");
      ctx.globalAlpha = 0.16;
      ctx.fillStyle = cloud;
      ctx.fillRect(0, 0, width, height);
    }
  ctx.fillStyle = "#dfe9ff";
  for (let i = 0; i < 360; i++) {
    ctx.globalAlpha = 0.15 + random() * 0.45;
    const size = random() < 0.92 ? 1 : 1.8;
    ctx.fillRect(random() * width, random() * height, size, size);
  }
}
const backdrop = document.createElement("canvas");
backdrop.width = 0;
function drawSky(width: number, height: number, project?: Project) {
  if (backdrop.width !== canvas.width || backdrop.height !== canvas.height) {
    backdrop.width = canvas.width;
    backdrop.height = canvas.height;
    const sky = required(backdrop.getContext("2d"), "sky");
    sky.scale(canvas.width / width, canvas.height / height);
    paintBackdrop(sky, width, height);
  }
  ctx.globalAlpha = 1;
  ctx.drawImage(backdrop, 0, 0, width, height);
  // Dust spread through the scene, so turning the view shows its depth.
  if (!project) return;
  const dust = seeded(11);
  ctx.fillStyle = "#a9c4ff";
  for (let i = 0; i < 500; i++) {
    const point = project((dust() - 0.5) * 9, (dust() - 0.5) * 5, (dust() - 0.5) * 9);
    const opacity = 0.12 + dust() * 0.3;
    if (point.perspective <= 0 || point.perspective > 4) continue;
    ctx.globalAlpha = opacity * depthLight(point.distance);
    const size = 0.8 * point.perspective;
    ctx.fillRect(point.x, point.y, size, size);
  }
}
// Push apart circles that overlap, keeping `margin` between them.
function separate(points: Point[], radii: number[], margin: number) {
  for (let pass = 0; pass < 200; pass++) {
    let moved = false;
    for (let i = 0; i < points.length; i++)
      for (let j = i + 1; j < points.length; j++) {
        const dx = points[j].x - points[i].x;
        const dy = points[j].y - points[i].y;
        const room = radii[i] + radii[j] + margin;
        const squared = dx * dx + dy * dy;
        if (squared >= (room - 0.001) ** 2) continue;
        const distance = Math.max(0.01, Math.sqrt(squared));
        const shift = (room - distance) / 2;
        points[i].x -= (dx / distance) * shift;
        points[i].y -= (dy / distance) * shift;
        points[j].x += (dx / distance) * shift;
        points[j].y += (dy / distance) * shift;
        moved = true;
      }
    if (!moved) break;
  }
}
// Inside one crate: each directory is a constellation of its files, deeper
// directories lower down, changed files shining brighter the more they are
// depended on, and files of other crates that the change touches on an outer
// ring, grouped by crate. Lines are real dependencies: cyan inside the crate,
// green to what a changed file depends on, blue from what depends on it.
let hoveredStar: number | null = null;
// `weight` ranks names when there is no room for all of them: changed files
// for a directory, touched files for another crate.
interface ConstellationGroup {
  name: string;
  at: Point3;
  outer: boolean;
  weight: number;
}
let constellationLayout: { key: string; stars: Map<number, Point3>; groups: ConstellationGroup[] } | null =
  null;
function layOutConstellation(scope: ReturnType<typeof currentChangeScope>, home: number | null, degree: Map<number, number>) {
  const { changeMarks: marks, changed, affected } = scope;
  const key = scope.key;
  if (constellationLayout?.key === key) return constellationLayout;
  const directory = (id: number) => marks[id].path.split("/").slice(0, -1).join("/") || ".";
  const byDegree = (a: number, b: number) =>
    Number(changed.has(b)) - Number(changed.has(a)) || (degree.get(b) ?? 0) - (degree.get(a) ?? 0) || a - b;
  const inner = new Map<string, number[]>();
  const outer = new Map<string, number[]>();
  for (const id of affected) {
    const crate = marks[id].crate;
    const groups = crate === home ? inner : outer;
    const name = crate === home ? directory(id) : crate === null ? "削除されたファイル" : nodes[crate].name;
    groups.set(name, [...(groups.get(name) ?? []), id]);
  }
  const stars = new Map<number, Point3>();
  const groups: ConstellationGroup[] = [];
  // A golden-angle spiral with an independent radial sequence fills the
  // volume instead of placing every file on the surface of a sphere.
  const place = (ids: number[], centre: Point3, size: number) =>
    ids.sort(byDegree).forEach((id, i) => {
      const y = 1 - (2 * (i + 0.5)) / ids.length;
      const radius = size * Math.cbrt(((i + 1) * 0.754877666) % 1);
      const ring = Math.sqrt(1 - y * y);
      stars.set(id, {
        x: centre.x + Math.cos(i * 2.39996) * ring * radius,
        y: centre.y + y * radius * 0.8,
        z: centre.z + Math.sin(i * 2.39996) * ring * radius,
      });
    });
  // Constellations on a golden spiral, largest in the middle, then pushed apart.
  const clusters = [...inner].sort(([, a], [, b]) => b.length - a.length);
  const sizes = clusters.map(([, ids]) => 14 + 9 * Math.sqrt(ids.length));
  let area = 0;
  const centres = clusters.map((_, i) => {
    const distance = Math.sqrt(area);
    area += (2 * sizes[i] + 30) ** 2 / Math.PI;
    return { x: Math.cos(i * 2.39996) * distance, y: Math.sin(i * 2.39996) * distance };
  });
  separate(centres, sizes, 30);
  clusters.forEach(([name, ids], i) => {
    const depth = name === "." ? 0 : name.split("/").length - 1;
    const centre = { x: centres[i].x, y: 90 - depth * 90, z: centres[i].y };
    // The same internal-reference ratio shown in the tooltip controls the
    // spread. Leave unmeasured directories at their normal size.
    const cohesion = marks[ids[0]].owner.cohesion;
    const radius = sizes[i] * (1 - 0.42 * (cohesion ?? 0));
    place(ids, centre, radius);
    groups.push({
      name,
      at: { ...centre, y: centre.y + radius * 0.8 + 12 },
      outer: false,
      weight: ids.filter((id) => changed.has(id)).length,
    });
  });
  // Other crates on a ring around them, each given an arc for its files.
  const reach = Math.max(80, ...centres.map((centre, i) => Math.hypot(centre.x, centre.y) + sizes[i])) + 110;
  const others = [...outer].sort(([a], [b]) => a.localeCompare(b));
  const total = others.reduce((sum, [, ids]) => sum + Math.sqrt(ids.length) + 1, 0);
  let turn = -Math.PI / 2;
  for (const [name, ids] of others) {
    const span = ((Math.sqrt(ids.length) + 1) / total) * Math.PI * 2;
    const angle = turn + span / 2;
    turn += span;
    const size = Math.min(8 + 4 * Math.sqrt(ids.length), (reach * span) / 2.4);
    // A gentle wave keeps the ring from reading as a flat plate.
    const lift = Math.sin(angle * 3) * reach * 0.25;
    place(ids, { x: Math.cos(angle) * reach, y: lift, z: Math.sin(angle) * reach }, size);
    groups.push({
      name,
      at: { x: Math.cos(angle) * (reach + 40), y: lift + size + 10, z: Math.sin(angle) * (reach + 40) },
      outer: true,
      weight: ids.length,
    });
  }
  constellationLayout = { key, stars, groups };
  return constellationLayout;
}
// Fits layout coordinates into the 3D scene, about ±1.6 across.
function sceneFit(points: Point3[], minSpan = 1) {
  const xs = points.map((point) => point.x);
  const zs = points.map((point) => point.z);
  const ys = points.map((point) => point.y);
  const middle = {
    x: (Math.max(...xs) + Math.min(...xs)) / 2,
    y: (Math.max(...ys) + Math.min(...ys)) / 2,
    z: (Math.max(...zs) + Math.min(...zs)) / 2,
  };
  const span = Math.max(
    minSpan,
    Math.max(...xs) - Math.min(...xs),
    Math.max(...ys) - Math.min(...ys),
    Math.max(...zs) - Math.min(...zs)
  );
  const scale = 3.2 / span;
  return (point: Point3): Position3D => [
    (point.x - middle.x) * scale,
    (point.y - middle.y) * scale,
    (point.z - middle.z) * scale,
  ];
}
function drawConstellation(scope: ReturnType<typeof currentChangeScope>, project: Project) {
  const { changeMarks: marks, changed, changeConnections } = scope;
  const home = scope.crate ?? marks[[...changed][0]]?.crate ?? null;
  const degree = new Map<number, number>();
  for (const [from, to] of changeConnections) for (const id of [from, to]) degree.set(id, (degree.get(id) ?? 0) + 1);
  const { stars, groups } = layOutConstellation(scope, home, degree);
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  const toScene = sceneFit([...stars.values()]);
  const at = (point: Point3) => project(...toScene(point));
  const projected = new Map([...stars].map(([id, point]) => [id, at(point)]));
  drawSky(width, height, project);
  ctx.globalCompositeOperation = "lighter";
  const faint = Math.min(0.5, 60 / Math.max(1, changeConnections.length));
  ctx.lineWidth = 0.8;
  for (const [from, to, kind] of changeConnections) {
    const [a, b] = [projected.get(from)!, projected.get(to)!];
    const touching = hoveredStar === from || hoveredStar === to;
    const local = marks[from].crate === home && marks[to].crate === home;
    let color = local ? "#7fd4ff" : changed.has(from) ? "#74dfbc" : "#87bdff";
    if (kind === "added") color = "#65f2a8";
    else if (kind === "removed") color = "#ff8194";
    ctx.strokeStyle = color;
    ctx.globalAlpha = (hoveredStar === null ? faint : touching ? 0.9 : faint * 0.25) * depthLight((a.distance + b.distance) / 2);
    ctx.beginPath();
    ctx.moveTo(a.x, a.y);
    ctx.lineTo(b.x, b.y);
    ctx.stroke();
  }
  const most = Math.max(1, ...degree.values());
  for (const [id, star] of projected) {
    const lit = hoveredStar === null || hoveredStar === id;
    const inside = marks[id].crate === home;
    const near = Math.pow(star.perspective, 1.4);
    if (changed.has(id)) {
      const size = (3 + 9 * Math.sqrt((degree.get(id) ?? 0) / most)) * near;
      const halo = ctx.createRadialGradient(star.x, star.y, 0, star.x, star.y, size * 2);
      halo.addColorStop(0, marks[id].removed ? "#ff8194" : "#ffb866");
      halo.addColorStop(1, "transparent");
      ctx.globalAlpha = (lit ? 0.87 : 0.38) * depthLight(star.distance);
      ctx.fillStyle = halo;
      ctx.fillRect(star.x - size * 2, star.y - size * 2, size * 4, size * 4);
      ctx.globalAlpha = hoveredStar === id ? 1 : 0.32 + depthLight(star.distance) * 0.68;
      ctx.fillStyle = "#fff6e6";
      ctx.beginPath();
      ctx.arc(star.x, star.y, 1.2 + size * 0.18, 0, Math.PI * 2);
      ctx.fill();
    } else {
      ctx.globalAlpha = (inside ? 0.8 : 0.55) * depthLight(star.distance);
      ctx.fillStyle = inside ? "#8fc4ff" : "#9d8cff";
      ctx.beginPath();
      ctx.arc(star.x, star.y, (inside ? 1.6 : 1.3) * near, 0, Math.PI * 2);
      ctx.fill();
    }
    visibleFilePoints.push({ ...star, radius: 4, file: marks[id], isChanged: changed.has(id) });
  }
  ctx.globalCompositeOperation = "source-over";
  // Names: the hovered file and its directory first, then directories with
  // the most changes, other crates, and the most depended-on changed files.
  // Directories show their last part only; zooming in makes room for more.
  const placed: DOMRect[] = [];
  const label = (text: string, point: Point, font: string, color: string) => {
    ctx.font = font;
    const textWidth = ctx.measureText(text).width;
    const box = new DOMRect(point.x - textWidth / 2 - 8, point.y - 15, textWidth + 16, 21);
    if (placed.some((other) => overlaps(box, other))) return;
    placed.push(box);
    ctx.globalAlpha = 1;
    ctx.fillStyle = color;
    ctx.strokeText(text, point.x, point.y);
    ctx.fillText(text, point.x, point.y);
  };
  ctx.lineWidth = 3;
  ctx.lineJoin = "round";
  ctx.strokeStyle = "#050a14";
  ctx.textAlign = "center";
  const inner = groups.filter((group) => !group.outer).sort((a, b) => b.weight - a.weight);
  const outer = groups.filter((group) => group.outer).sort((a, b) => b.weight - a.weight);
  const tail = (name: string, parts: number) => name.split("/").slice(-parts).join("/");
  const short = (name: string) =>
    inner.some((other) => other.name !== name && tail(other.name, 1) === tail(name, 1)) ? tail(name, 2) : tail(name, 1);
  const room = Math.round((10 * camera.zoom) / DEFAULT_ZOOM);
  if (hoveredStar !== null && projected.has(hoveredStar)) {
    const point = projected.get(hoveredStar)!;
    label(marks[hoveredStar].label, { x: point.x, y: point.y - 14 }, "600 12px system-ui", "#ffffff");
    const home = inner.find((group) => marks[hoveredStar!].path.startsWith(group.name + "/"));
    if (home) label(home.name, at(home.at), "600 12px system-ui", "#d6ecff");
  }
  for (const group of inner.slice(0, room)) label(short(group.name), at(group.at), "600 11px system-ui", "#9fd0ff");
  for (const group of outer) label(group.name, at(group.at), "11px system-ui", "#b4a8ff");
  const named = [...changed].sort((a, b) => (degree.get(b) ?? 0) - (degree.get(a) ?? 0)).slice(0, room);
  for (const id of named) {
    const point = projected.get(id)!;
    // `mod.rs` and friends say nothing alone, so they keep their directory.
    const parts = marks[id].path.split("/");
    const name = /^(mod|lib|main)[.]rs$/.test(parts.at(-1)!) ? parts.slice(-2).join("/") : parts.at(-1)!;
    label(name, { x: point.x, y: point.y + 16 }, "11px system-ui", "#ffe2bd");
  }
  ctx.textAlign = "start";
}
// Input always takes precedence over the introductory orbit or a fly-through.
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
let animationFrame = 0;
let orbitFrame = 0;
let orbitEnd = 0;
function stopCameraMotion() {
  if (!movingCamera) return;
  cancelAnimationFrame(animationFrame);
  cancelAnimationFrame(orbitFrame);
  clearTimeout(orbitEnd);
  animationFrame = orbitFrame = 0;
  movingCamera = false;
  canvas.style.opacity = "";
  draw();
}
document.addEventListener("pointerdown", stopCameraMotion, true);
document.addEventListener("keydown", stopCameraMotion, true);
function animateCamera(duration: number, update: (eased: number) => void, finish: () => void) {
  stopCameraMotion();
  if (reducedMotion.matches) {
    finish();
    return;
  }
  const start = performance.now();
  movingCamera = true;
  function step(now: number) {
    const t = Math.max(0, Math.min(1, (now - start) / duration));
    update(1 - (1 - t) ** 3);
    if (t < 1) {
      draw();
      animationFrame = requestAnimationFrame(step);
    } else {
      animationFrame = 0;
      movingCamera = false;
      canvas.style.opacity = "";
      finish();
    }
  }
  step(start);
}
// Settle once into the unobstructed overview. No continuous camera motion.
function introduceGalaxies() {
  if (document.hidden || !visibleChangeCrates.length || reducedMotion.matches) return;
  animateCamera(1450, (t) => {
    camera.yaw = -14 * (1 - t);
    camera.pitch = 9 * (1 - t);
  }, draw);
}
// Zoom by a fixed amount over time, independent of frame rate.
function fly(factor: number, centre: Point, then: () => void) {
  let previous = 0;
  animateCamera(450, (t) => {
    zoomBy(factor ** (t - previous), centre);
    previous = t;
    canvas.style.opacity = String(1 - t * 0.9);
  }, then);
}
function flyInto(crate: number, centre: Projection) {
  fly(5, centre, () => {
    changeCrate.value = String(crate);
    changeCrate.onchange!(new Event("change"));
  });
}
function flyOut() {
  fly(0.35, { x: canvas.clientWidth / 2, y: canvas.clientHeight / 2 }, () => {
    changeCrate.value = "";
    fitChangeView();
    const target = camera.zoom;
    animateCamera(450, (t) => {
      camera.zoom = target * (1 + 0.8 * (1 - t));
      canvas.style.opacity = String(0.1 + 0.9 * t);
    }, draw);
  });
}
// Scroll and pointer events can arrive much faster than the display refreshes.
function drawOrbit() {
  hoveredGalaxy = hoveredStar = null;
  if (!movingCamera) {
    movingCamera = true;
    draw();
  } else if (!orbitFrame) {
    orbitFrame = requestAnimationFrame(() => {
      orbitFrame = 0;
      draw();
    });
  }
  clearTimeout(orbitEnd);
  orbitEnd = window.setTimeout(stopCameraMotion, 110);
}
function drawChangeSummary(scope: ReturnType<typeof currentChangeScope>, project: Project) {
  const { changed, overview } = scope;
  if (!overview) return;
  const { links } = overview;
  drawSky(canvas.clientWidth, canvas.clientHeight, project);
  const centres = renderGalaxies(overview, scope, project, GALAXY_FOCAL);

  // Dependency flows of the galaxy under the pointer.
  if (hoveredGalaxy !== null) {
    const flows = links.filter(([from, to]) => from === hoveredGalaxy || to === hoveredGalaxy);
    const most = Math.max(1, ...flows.map(([, , count]) => count));
    ctx.font = "600 11px system-ui";
    ctx.textAlign = "center";
    for (const [from, to, count] of flows) {
      const out = from === hoveredGalaxy;
      const [a, b] = [centres.get(from)!, centres.get(to)!];
      const bend = { x: (a.x + b.x) / 2 - (b.y - a.y) * 0.18, y: (a.y + b.y) / 2 + (b.x - a.x) * 0.18 };
      const color = out ? "#74dfbc" : "#87bdff";
      ctx.globalAlpha = 0.35 + 0.55 * (count / most);
      ctx.strokeStyle = color;
      ctx.lineWidth = semanticFiles.length ? 1 + 4 * Math.sqrt(count / most) : 1.5;
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.quadraticCurveTo(bend.x, bend.y, b.x, b.y);
      ctx.stroke();
      drawDependencyArrow(bend, b, color, 10);
      ctx.globalAlpha = 1;
      ctx.fillStyle = color;
      if (semanticFiles.length)
        ctx.fillText(String(count), (a.x + 2 * bend.x + b.x) / 4, (a.y + 2 * bend.y + b.y) / 4 - 4);
    }
    ctx.textAlign = "start";
  }

  // Names under the galaxies with changes, larger ones first.
  ctx.lineWidth = 3;
  ctx.lineJoin = "round";
  ctx.strokeStyle = "#050a14";
  ctx.textAlign = "center";
  const placed = visibleChangeCrates.map((p) => new DOMRect(p.x - p.radius, p.top, 2 * p.radius, p.bottom - p.top));
  const priority = (p: typeof visibleChangeCrates[number]) => p.index === hoveredGalaxy ? Infinity : p.count;
  for (const point of [...visibleChangeCrates].sort((a, b) => priority(b) - priority(a))) {
    if (changed.size && !point.count && point.index !== hoveredGalaxy) continue;
    const name = nodes[point.index].name + (point.count ? " · 変更 " + point.count : "");
    ctx.font = point.perspective > 1.19 ? "600 13px system-ui" : "600 12px system-ui";
    const textWidth = ctx.measureText(name).width;
    const x = Math.max(textWidth / 2 + 5, Math.min(canvas.clientWidth - textWidth / 2 - 5, point.x));
    for (const y of [point.bottom + 17, point.top - 7]) {
      const box = new DOMRect(x - textWidth / 2 - 4, y - 13, textWidth + 8, 17);
      if (box.top < 0 || box.bottom > canvas.clientHeight || placed.some((other) => overlaps(box, other))) continue;
      placed.push(box);
      ctx.globalAlpha = hoveredGalaxy === null || hoveredGalaxy === point.index ? Math.min(1, point.perspective) : 0.55;
      ctx.fillStyle = "#ffe8c8";
      ctx.strokeText(name, x, y);
      ctx.fillText(name, x, y);
      break;
    }
  }
  ctx.textAlign = "start";
}
function drawChangedFiles(project: Project, scope: ReturnType<typeof currentChangeScope>) {
  if (scope.summary) {
    drawChangeSummary(scope, project);
    return;
  }
  if (scope.space) {
    drawConstellation(scope, project);
    return;
  }
  const { changeMarks: marks, changed, affected, changeConnections } = scope;
  const positions = new Map([...affected].map((id) => [id, project(...marks[id].position)]));
  // A large change draws thousands of edges. Fade the unchanged ones and drop
  // their arrows so the changed files stay readable.
  const dense = changeConnections.length > DENSE_EDGES;
  const faint = Math.max(0.05, Math.min(0.6, 150 / changeConnections.length));
  const degree = new Map<number, number>();
  ctx.setLineDash([]);
  ctx.lineWidth = 1.3;
  for (const [from, to, kind, count] of changeConnections) {
    let a = positions.get(from)!;
    let b = positions.get(to)!;
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const length = Math.hypot(dx, dy);
    if (kind && length) {
      const offset = kind === "added" ? 2 : -2;
      const x = (-dy / length) * offset;
      const y = (dx / length) * offset;
      a = { ...a, x: a.x + x, y: a.y + y };
      b = { ...b, x: b.x + x, y: b.y + y };
    }
    let color = "#91b9e8";
    if (kind === "added") color = "#65f2a8";
    else if (kind === "removed") color = "#ff8194";
    else if (!dependency_changes) {
      color = changed.has(from) ? (changed.has(to) ? "#ffca82" : "#74dfbc") : "#87bdff";
    }
    ctx.setLineDash(kind === "removed" ? [5, 4] : []);
    ctx.lineWidth = kind ? 1.8 : 0.85;
    ctx.globalAlpha = kind ? 0.95 : dependency_changes ? Math.min(0.33, faint) : faint;
    ctx.strokeStyle = color;
    ctx.beginPath();
    ctx.moveTo(a.x, a.y);
    ctx.lineTo(b.x, b.y);
    ctx.stroke();
    if (kind || !dense) drawDependencyArrow(a, b, color, markerRadius(b, changed.has(to) ? 5 : 3) + 3);
    for (const id of [from, to]) degree.set(id, (degree.get(id) ?? 0) + 1);
    visibleReviewEdges.push({ a, b, source: marks[from], target: marks[to], change: true, kind, count });
  }
  const ordered = [...positions].sort(([, a], [, b]) => a.distance - b.distance);
  for (const [id, point] of ordered) {
    const isChanged = changed.has(id);
    const radius = markerRadius(point, isChanged ? 5 : 3);
    visibleFilePoints.push({ ...point, radius, file: marks[id], isChanged });
    const color = marks[id].removed ? "#ff8194" : isChanged ? "#ffca82" : "#9dbbdf";
    drawMarker(point, radius, color, isChanged ? 1 : depthLight(point.distance), isChanged);
  }
  // Name changed files before neighbours, and in a large change only the most
  // connected ones. Skip any name that would overlap one already drawn.
  // Hovering still names every file.
  let named = ordered.filter(([id]) => changed.has(id) || affected.size <= 12);
  if (dense) {
    named.sort(([a], [b]) => (degree.get(b) ?? 0) - (degree.get(a) ?? 0));
    named = named.slice(0, DENSE_LABELS);
  }
  named.sort(([a], [b]) => Number(changed.has(b)) - Number(changed.has(a)));
  ctx.lineWidth = 3;
  ctx.lineJoin = "round";
  ctx.strokeStyle = "#07111f";
  const placed: DOMRect[] = [];
  for (const [id, point] of named) {
    const isChanged = changed.has(id);
    ctx.font = (isChanged ? "600 " : "") + "12px system-ui";
    const x = point.x + markerRadius(point, isChanged ? 5 : 3) + 5;
    const name = marks[id].label;
    const box = new DOMRect(x - 2, point.y - 10, ctx.measureText(name).width + 4, 18);
    if (placed.some((other) => overlaps(box, other))) continue;
    placed.push(box);
    ctx.globalAlpha = isChanged ? 1 : 0.75;
    ctx.fillStyle = marks[id].removed ? "#ff8194" : isChanged ? "#ffe2bd" : "#b9cde6";
    ctx.strokeText(name, x, point.y + 4);
    ctx.fillText(name, x, point.y + 4);
  }
}
const DENSE_EDGES = 300;
const DENSE_LABELS = 30;
function overlaps(a: DOMRect, b: DOMRect) {
  return a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
}
// Frame the changed files. Their neighbours may fall outside the canvas.
function fitChangeView() {
  stopCameraMotion();
  if (elements["structure-view"].value !== "changes") return;
  hoveredStar = hoveredGalaxy = null;
  camera.panX = camera.panY = 0;
  const scope = currentChangeScope();
  if (scope.space) {
    Object.assign(camera, { yaw: scope.summary ? 0 : 15, pitch: scope.summary ? 0 : 34, zoom: DEFAULT_ZOOM });
    draw();
    return;
  }
  for (let pass = 0; pass < 2; pass++) {
    draw();
    const framed = visibleFilePoints.filter((point) => point.isChanged);
    const xs = framed.map((point) => point.x);
    const ys = framed.map((point) => point.y);
    if (!xs.length) return;
    const [left, right, top, bottom] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
    if (!pass) {
      const fill = Math.min(
        (canvas.clientWidth * 0.3) / Math.max(right - left, 1),
        (canvas.clientHeight * 0.25) / Math.max(bottom - top, 1)
      );
      camera.zoom = Math.max(45, Math.min(700, camera.zoom * fill));
    } else {
      // Leave room on the right for the names.
      camera.panX = canvas.clientWidth * 0.35 - (left + right) / 2;
      camera.panY = canvas.clientHeight * 0.5 - (top + bottom) / 2;
    }
  }
  draw();
}
function clusterOutline(points: Projection[]) {
  const sorted = [...points].sort((a, b) => a.x - b.x || a.y - b.y);
  function half(sequence: Projection[]) {
    const result: Projection[] = [];
    for (const point of sequence) {
      while (result.length >= 2) {
        const a = result.at(-2)!;
        const b = result.at(-1)!;
        if ((b.x - a.x) * (point.y - a.y) > (b.y - a.y) * (point.x - a.x)) break;
        result.pop();
      }
      result.push(point);
    }
    return result.slice(0, -1);
  }
  return [...half(sorted), ...half(sorted.reverse())];
}
function drawCrateClusters(projected: Projection[]) {
  for (const [crate, files] of workspaceFileGraph.crateFiles.entries()) {
    if (!files.length || (!matches.has(crate) && crate !== selected)) continue;
    const active = crate === selected;
    if (!active && files.length < 4) continue;
    const outline = clusterOutline([points[crate], ...files.map((id) => projected[id])]);
    if (outline.length < 2) continue;
    const color = colors[nodes[crate].group];
    ctx.strokeStyle = color;
    ctx.fillStyle = color;
    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    ctx.beginPath();
    ctx.moveTo(outline[0].x, outline[0].y);
    for (const point of outline.slice(1)) ctx.lineTo(point.x, point.y);
    ctx.closePath();
    ctx.globalAlpha = active ? 0.17 : 0.055;
    ctx.lineWidth = active ? 9 : 5;
    ctx.fill();
    ctx.stroke();
    if (active) {
      ctx.globalAlpha = 0.52;
      ctx.lineWidth = 1;
      ctx.stroke();
    }
  }
  ctx.lineCap = "butt";
}
function drawWorkspaceFiles(project: Project, changeScope: ReturnType<typeof currentChangeScope> | null) {
  const { marks, connections, reviewConnections, directories } = workspaceFileGraph;
  const view = elements["structure-view"].value;
  if (changeScope) {
    drawChangedFiles(project, changeScope);
    return;
  }
  const projected = marks.map((item) => project(...item.position));
  ctx.setLineDash([]);
  drawCrateClusters(projected);
  ctx.lineWidth = 0.65;
  if (view === "all")
    for (const focused of [false, true]) {
      ctx.strokeStyle = focused ? "#83baff" : "#708aaa";
      ctx.globalAlpha = focused ? 0.22 : 0.055;
      ctx.beginPath();
      for (const [from, to] of connections) {
        if ((marks[from].crate === selected || marks[to].crate === selected) !== focused) continue;
        const a = projected[from];
        const b = projected[to];
        ctx.moveTo(a.x, a.y);
        ctx.lineTo(b.x, b.y);
      }
      ctx.stroke();
    }
  ctx.strokeStyle = "#ffc18a";
  ctx.lineWidth = view === "review" ? 2 : 1.15;
  ctx.globalAlpha = view === "review" ? 0.95 : 0.65;
  ctx.beginPath();
  for (const [from, to] of view === "tree" ? [] : reviewConnections) {
    const a = projected[from];
    const b = projected[to];
    visibleReviewEdges.push({ a, b, source: marks[from], target: marks[to] });
    ctx.moveTo(a.x, a.y);
    ctx.lineTo(b.x, b.y);
  }
  ctx.stroke();

  const directoryPoints = new Map(directories.map((entry) => [entry, project(...entry.position)]));
  ctx.lineWidth = 0.85;
  ctx.strokeStyle = "#8ba4bf";
  ctx.globalAlpha = view === "tree" ? 0.48 : 0.24;
  ctx.beginPath();
  for (const [entry, point] of directoryPoints) {
    if (!entry.parent) continue;
    const parent = directoryPoints.get(entry.parent)!;
    ctx.moveTo(parent.x, parent.y);
    ctx.lineTo(point.x, point.y);
  }
  marks.forEach((file, index) => {
    if (view !== "tree" && file.crate !== selected) return;
    const parent = directoryPoints.get(file.owner)!;
    ctx.moveTo(parent.x, parent.y);
    ctx.lineTo(projected[index].x, projected[index].y);
  });
  ctx.stroke();
  for (const [entry, point] of directoryPoints) {
    const radius = markerRadius(point, 2.65);
    visibleDirectories.push({ ...point, radius, entry });
    ctx.globalAlpha = depthLight(point.distance);
    ctx.fillStyle = entry.layer ? "#bad5f4" : "#8095b0";
    ctx.fillRect(point.x - radius, point.y - radius, radius * 2, radius * 2);
  }
  ctx.lineWidth = 1;
  projected
    .map((point, index) => ({ ...point, index }))
    .sort((a, b) => a.distance - b.distance)
    .forEach((point) => {
      const file = marks[point.index];
      const focused = file.crate === selected;
      const radius = markerRadius(point, focused ? 2.5 : 1.65);
      visibleFilePoints.push({ ...point, radius, file });
      ctx.globalAlpha = depthLight(point.distance) * (focused ? 1 : 0.65);
      ctx.fillStyle = colors[nodes[file.crate].group];
      ctx.beginPath();
      ctx.arc(point.x, point.y, radius, 0, Math.PI * 2);
      ctx.fill();
    });
}
function drawCodeGraph(graph: CodeGraph, project: Project, width: number, height: number) {
  const { root, neighbors, fileDependencies } = graph;
  const firstCount = graph.fileDependencies ? graph.firstCount : 0;
  const marks = [root, ...neighbors];
  const positions = marks.map((item, index) => {
    if (!index) return project(0, 0, 0);
    const outer = item.hops === 2;
    const slot = outer ? index - firstCount : index;
    const count = fileDependencies ? (outer ? neighbors.length - firstCount : firstCount) : neighbors.length;
    const angle = slot * Math.PI * (3 - Math.sqrt(5)) + (outer ? 0.8 : 0);
    const vertical = 1 - (2 * (slot - 0.5)) / count;
    const radius = Math.sqrt(1 - vertical * vertical);
    const shell = fileDependencies ? (outer ? 1.35 : 0.73) : 1.2;
    return project(radius * Math.cos(angle) * shell, vertical * shell, radius * Math.sin(angle) * shell);
  });
  points = positions.map((point, index) => ({ ...point, index }));
  const connectionsToDraw: LocalEdge[] = graph.fileDependencies
    ? graph.connections
    : neighbors.map((_, index) => [0, index + 1]);
  for (const [from, to, count] of connectionsToDraw) {
    const source = positions[from];
    const target = positions[to];
    const color = from === 0 ? "#77c5ff" : to === 0 ? "#ffc675" : "#a6b6cf";
    ctx.globalAlpha = fileDependencies ? (from === 0 || to === 0 ? 0.72 : 0.34) : 0.45;
    ctx.strokeStyle = fileDependencies ? color : "#8db6cb";
    ctx.beginPath();
    ctx.moveTo(source.x, source.y);
    ctx.lineTo(target.x, target.y);
    ctx.stroke();
    if (fileDependencies) {
      drawDependencyArrow(source, target, color, markerRadius(target, to === 0 ? 10 : 6) + 5);
    }
    visibleEdges.push([from, to, count]);
  }
  [...points]
    .sort((a, b) => a.distance - b.distance)
    .forEach((point) => {
      const radius = markerRadius(point, point.index ? 6 : 10);
      visiblePoints.push({ ...point, radius });
      drawMarker(
        point,
        radius,
        point.index ? (marks[point.index].hops === 2 ? "#a6b6cf" : "#75b7ff") : "#ffc675",
        depthLight(point.distance),
        point.index === 0
      );
      ctx.globalAlpha = 1;
      if (neighbors.length <= 20 || point.index === 0) {
        const fontSize = labelFontSize(point, point.index ? 13 : 15);
        ctx.font = (point.index ? "" : "600 ") + fontSize + "px system-ui";
        ctx.fillStyle = "#edf3fc";
        ctx.fillText(
          marks[point.index].label,
          point.x + radius + 4,
          point.y - 4,
          Math.max(10, width - point.x - radius - 8)
        );
      }
    });
  ctx.globalAlpha = 1;
  ctx.fillStyle = "#edf3fc";
  ctx.font = "14px system-ui";
  const caption = graph.fileDependencies
    ? "ファイル依存 · " + marks.length + " ファイル / " + graph.connections.length + " 本 · 青は依存先、橙は依存元"
    : (graph.symbol
        ? graph.indexed
          ? "Pion / SCIP で解決した参照"
          : "名前が一致する参照候補"
        : "ファイル内の宣言") +
      " " +
      neighbors.length +
      " / " +
      graph.total;
  ctx.fillText(caption, 14, height - 18, Math.max(10, width - 28));
}
function activateCodeNode(index: number) {
  if (!codeGraph) return;
  if (codeGraph.fileDependencies && index) {
    openFileDependencies(codeGraph.neighbors[index - 1].file, codeGraph.root.file);
    return;
  }
  if (!codeGraph.fileDependencies && !codeGraph.symbol && index) {
    openCodeGraph(codeGraph.path, codeGraph.neighbors[index - 1]);
    return;
  }
  const item = index ? codeGraph.neighbors[index - 1] : codeGraph.root;
  jumpToReference(item);
}
function jumpToReference(item: SourceTarget) {
  if (codeGraph) {
    codeGraph = null;
    renderGraphMode();
  }
  if (item.crate !== undefined && item.crate !== sourceCrate) {
    choose(item.crate);
  }
  setPanel("source");
  showLine(item.path, item.line);
}

const tooltip = byId("graph-tooltip", "div");
const kindLabels = { normal: "通常", dev: "開発", build: "ビルド" };
function hideTooltip() {
  tooltip.hidden = true;
}
function filePointAt(x: number, y: number) {
  let nearest;
  let distance = 6;
  for (const point of visibleFilePoints) {
    const offset = Math.hypot(point.x - x, point.y - y);
    if (offset <= distance) {
      nearest = point;
      distance = offset;
    }
  }
  return nearest;
}
// The arms may extend far beyond the core, especially in an inclined disc.
function galaxyAt(x: number, y: number) {
  return visibleChangeCrates.find((point) => {
    if (Math.hypot(point.x - x, point.y - y) <= point.radius) return true;
    if (y < point.top - 6 || y > point.bottom + 6) return false;
    for (const star of point.stars.values()) {
      if (star.perspective > 0 && (star.x - x) ** 2 + (star.y - y) ** 2 <= 36) return true;
    }
    return false;
  });
}
function distanceToSegment(x: number, y: number, a: Point, b: Point) {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const lengthSquared = dx * dx + dy * dy;
  if (!lengthSquared) return Infinity;
  const fraction = Math.max(0, Math.min(1, ((x - a.x) * dx + (y - a.y) * dy) / lengthSquared));
  return Math.hypot(x - a.x - fraction * dx, y - a.y - fraction * dy);
}
function showTooltip(event: PointerEvent) {
  const rect = canvas.getBoundingClientRect();
  const x = event.clientX - rect.left;
  const y = event.clientY - rect.top;
  const node = [...visiblePoints]
    .reverse()
    .find((point) => Math.hypot(point.x - x, point.y - y) <= Math.max(8, point.radius + 3));
  const changeHit = codeGraph ? undefined : galaxyAt(x, y);
  if ((changeHit?.index ?? null) !== hoveredGalaxy) {
    hoveredGalaxy = changeHit?.index ?? null;
    draw();
  }
  const filePoint = !codeGraph && !node && !changeHit ? filePointAt(x, y) : null;
  const starId = filePoint ? workspaceFileGraph.changeMarks.indexOf(filePoint.file) : -1;
  if ((starId < 0 ? null : starId) !== hoveredStar) {
    hoveredStar = starId < 0 ? null : starId;
    draw();
  }
  const file = filePoint?.file;
  const directory =
    !codeGraph &&
    !node &&
    !file &&
    visibleDirectories.find((point) => Math.hypot(point.x - x, point.y - y) <= point.radius + 3)?.entry;
  if (changeHit) {
    tooltip.textContent =
      nodes[changeHit.index].name +
      "\nファイル " +
      workspaceFileGraph.crateFiles[changeHit.index].length +
      " · 変更 " +
      changeHit.count +
      "\n緑の線は依存先、青の線は依存元" +
      (semanticFiles.length ? "（数字は参照の本数）" : "（Cargo の直接依存）") +
      "\n押すとこのクレートのファイルを表示";
  } else if (directory) {
    const refs = directory.internal + directory.external;
    tooltip.textContent =
      directory.path +
      "\n" +
      (directory.layer?.name ?? "レイヤー未分類") +
      (refs
        ? "\n内部 " +
          directory.internal +
          " / 境界をまたぐ " +
          directory.external +
          " · 内部比率 " +
          Math.round((directory.cohesion ?? 0) * 100) +
          "%"
        : "\n解決済みのファイル間参照なし");
  } else if (file) {
    tooltip.textContent =
      file.label +
      (file.removed ? "\n現在のスナップショットにないファイル" : filePoint.isChanged ? "\n変更ファイル" : "") +
      (file.owner.layer ? "\n" + file.owner.layer.name : "") +
      (file.owner.cohesion === null || file.removed ? "" :
        "\nディレクトリ内の参照比率 " + Math.round(file.owner.cohesion * 100) + "%");
  } else if (node && codeGraph) {
    const item = node.index ? codeGraph.neighbors[node.index - 1] : codeGraph.root;
    tooltip.textContent = item.label + "\n" + item.path + ":" + item.line + (item.text ? "\n" + item.text : "");
  } else if (node) {
    const crate = nodes[node.index];
    const dependencies = activeEdges();
    const outgoing = dependencies.filter(([from]) => from === node.index).length;
    const incoming = dependencies.filter(([, to]) => to === node.index).length;
    const hops = analysis?.distance.get(node.index);
    tooltip.textContent =
      crate.name +
      "\n" +
      crate.path +
      "\n直接の依存先 " +
      outgoing +
      " 件 ／ 依存元 " +
      incoming +
      " 件" +
      (hops === undefined ? "" : "\n選択中のクレートから " + hops + " ホップ");
  } else {
    let closest = 6;
    let hit;
    for (const edge of visibleEdges) {
      const distance = distanceToSegment(x, y, points[edge[0]], points[edge[1]]);
      if (distance <= closest) {
        closest = distance;
        hit = edge;
      }
    }
    let review;
    for (const edge of visibleReviewEdges) {
      const distance = distanceToSegment(x, y, edge.a, edge.b);
      if (distance <= closest) {
        closest = distance;
        review = edge;
      }
    }
    if (review) {
      tooltip.textContent =
        review.source.label +
        " → " +
        review.target.label +
        (review.change
          ? "\n" +
            (review.kind === "added"
              ? "追加参照シンボル " + review.count + " 件"
              : review.kind === "removed"
                ? "削除参照シンボル " + review.count + " 件"
                : "現在の依存")
          : "\n" + review.source.owner.layer?.name + " → " + review.target.owner.layer?.name);
    } else {
      if (!hit) {
        hideTooltip();
        return;
      }
      const [from, to, kinds] = hit;
      if (codeGraph) {
        if (codeGraph.fileDependencies) {
          const source = from === 0 ? codeGraph.root : codeGraph.neighbors[from - 1];
          const target = to === 0 ? codeGraph.root : codeGraph.neighbors[to - 1];
          tooltip.textContent = source.label + " → " + target.label + " (" + kinds + " 件)";
        } else {
          const item = codeGraph.neighbors[to - 1];
          tooltip.textContent =
            codeGraph.root.label +
            " → " +
            item.label +
            "\n" +
            (codeGraph.symbol
              ? codeGraph.indexed
                ? "Pion / SCIP で解決した参照"
                : "識別子の一致による参照候補"
              : "このファイルにある宣言");
        }
      } else {
        const displayedKinds: CrateKind[] =
          elements.kind.value === "all" && Array.isArray(kinds) ? kinds : ["normal"];
        tooltip.textContent =
          nodes[from].name +
          " → " +
          nodes[to].name +
          "\n" +
          nodes[from].name +
          " が " +
          nodes[to].name +
          " に依存" +
          "\n" +
          displayedKinds.map((kind) => kindLabels[kind]).join("・") +
          "依存";
      }
    }
  }
  tooltip.hidden = false;
  tooltip.style.left = Math.max(8, Math.min(x + 14, rect.width - tooltip.offsetWidth - 8)) + "px";
  const below = y + 16;
  tooltip.style.top =
    (below + tooltip.offsetHeight < rect.height ? below : Math.max(8, y - tooltip.offsetHeight - 12)) + "px";
}
const graphSettings = byId("graph-settings", "details");
const changeBack = byId("change-back", "button");
function zoomedIntoChange() {
  return elements["structure-view"].value === "changes" && (changeFile.value !== "" || changeCrate.value !== "");
}
// Steps back out of a change: from one file to its crate, then to all crates.
function zoomOutOfChange() {
  hoveredStar = null;
  if (changeFile.value || !changeCrate.value) {
    changeFile.value = "";
    fitChangeView();
    return;
  }
  flyOut();
}
changeBack.onclick = zoomOutOfChange;
const explorerPanel = byId("explorer-panel", "div");
const browseDetails = byId("browse-details", "button");
const browseSource = byId("browse-source", "button");
const detailsPanel = byId("details-panel", "aside");
const browseTestPlan = byId("browse-test-plan", "button");
const testPlanPanel = byId("test-plan-panel", "aside");
const testPlan = payload("pion-test-plan");
const sceneFooter = required(document.querySelector<HTMLElement>(".scene-footer"), "map footer");
const explorer = byId("explorer", "div");
const explorerToggle = byId("toggle-explorer", "button");
const compact = matchMedia("(max-width: 760px)");
const graphView = byId("graph-viewport", "div");
const graphTab = byId("browse-graph", "button");
const inspector = byId("inspector", "div");
const inspect = byId("inspect", "button");
const quickSearch = byId("quick-search", "label");
const graphPath = byId("graph-path", "span");
const zoomLevel = byId("zoom-level", "output");
const filesTree = document.createElement("div");
filesTree.className = "branch";
const crateRows = new Map<number, HTMLButtonElement>();
const fileRows = new Map<string, HTMLButtonElement>();

function setExplorer(open: boolean) {
  if (open && compact.matches && !inspector.hidden) setPanel(null);
  const opening = open && explorerPanel.hidden;
  explorerPanel.hidden = !open;
  explorerToggle.setAttribute("aria-expanded", String(open));
  if (opening && selected !== null) {
    const file = !filesTree.hidden && filesTree.querySelector(".file-row[aria-current]");
    (file || crateRows.get(selected))?.scrollIntoView({ block: "nearest" });
  }
}
explorerToggle.onclick = () => setExplorer(explorerPanel.hidden);
compact.onchange = () => setExplorer(!compact.matches && !codeGraph);
function focusSearch() {
  setExplorer(true);
  elements.search.focus();
  elements.search.select();
}
byId("focus-search", "button").onclick = focusSearch;
byId("collapse-tree", "button").onclick = () => {
  for (const folder of filesTree.querySelectorAll("details")) folder.open = false;
};

function explorerRow(name: string, kind: "crate" | "file") {
  const button = document.createElement("button");
  button.className = kind + "-row";
  const svg = "http://www.w3.org/2000/svg";
  const icon = document.createElementNS(svg, "svg");
  icon.classList.add("icon");
  icon.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(svg, "use");
  use.setAttribute("href", kind === "crate" ? "#package" : "#code-icon");
  icon.append(use);
  const label = document.createElement("span");
  label.textContent = name;
  button.append(icon, label);
  return button;
}
function renderCrates() {
  crateRows.clear();
  explorer.replaceChildren();
  byId("match-count", "span").textContent = matches.size + " / " + nodes.length;
  if (!matches.size) {
    const message = document.createElement("p");
    message.textContent = "一致するクレートがありません。";
    explorer.append(message);
  }
  for (const index of matches) {
    const row = explorerRow(nodes[index].name, "crate");
    row.title = nodes[index].path;
    row.setAttribute("aria-expanded", "false");
    row.onclick = () => {
      if (selected === index) {
        filesTree.hidden = !filesTree.hidden;
        row.setAttribute("aria-expanded", String(!filesTree.hidden));
        if (!filesTree.hidden) row.scrollIntoView({ block: "nearest" });
      } else {
        choose(index);
      }
    };
    crateRows.set(index, row);
    explorer.append(row);
  }
  revealCrate();
}
function revealCrate() {
  const previous = explorer.querySelector(".crate-row[aria-current]");
  previous?.removeAttribute("aria-current");
  previous?.setAttribute("aria-expanded", "false");
  filesTree.remove();
  const row = selected === null ? null : crateRows.get(selected);
  if (!row) return;
  row.setAttribute("aria-current", "true");
  row.setAttribute("aria-expanded", "true");
  filesTree.hidden = false;
  row.after(filesTree);
  row.scrollIntoView({ block: "nearest" });
}
function renderFiles() {
  filesTree.replaceChildren();
  fileRows.clear();
  const branches = new Map<string, HTMLDivElement>();
  for (const path of Object.keys(sourceFiles).sort()) {
    const parts = path.split("/");
    const name = parts.pop()!;
    let parent = filesTree;
    let prefix = "";
    for (const part of parts) {
      prefix += part + "/";
      let branch = branches.get(prefix);
      if (!branch) {
        const folder = document.createElement("details");
        folder.open = prefix === "src/";
        const summary = document.createElement("summary");
        summary.textContent = part;
        branch = document.createElement("div");
        branch.className = "branch";
        folder.append(summary, branch);
        parent.append(folder);
        branches.set(prefix, branch);
      }
      parent = branch;
    }
    const file = explorerRow(name, "file");
    file.title = path;
    file.onclick = () => {
      setPanel("source");
      showLine(path, 1);
      sourceUI["source-lines"].focus({ preventScroll: true });
    };
    parent.append(file);
    fileRows.set(path, file);
  }
  if (!fileRows.size) {
    const empty = document.createElement("p");
    empty.textContent = "収録された Rust ファイルはありません。";
    filesTree.append(empty);
  }
}
function highlightFile() {
  filesTree.querySelector("[aria-current]")?.removeAttribute("aria-current");
  if (openPanel !== "source") return;
  if (selected !== null && filesTree.hidden) revealCrate();
  const row = fileRows.get(sourceUI["source-file"].value);
  if (!row) return;
  row.setAttribute("aria-current", "true");
  for (let folder = row.closest("details"); folder; folder = folder.parentElement?.closest("details") ?? null) {
    folder.open = true;
  }
  row.scrollIntoView({ block: "nearest" });
}

const pointers = new Map<number, Point>();
let gesture: Gesture | null = null;
let openPanel: Panel | null = null;
function setPanel(panel: Panel | null) {
  openPanel = panel;
  if (panel && compact.matches) setExplorer(false);
  inspector.hidden = panel !== "details" && panel !== "plan";
  byId("panel-title", "h2").textContent = panel === "plan" ? "テスト計画" : "クレート詳細";
  graphView.hidden = panel === "source";
  graphTab.setAttribute("aria-pressed", String(!graphView.hidden));
  inspect.setAttribute("aria-expanded", String(panel === "details"));
  highlightFile();
  highlightProblem();
  detailsPanel.hidden = panel !== "details";
  sourceUI["source-panel"].hidden = panel !== "source";
  testPlanPanel.hidden = panel !== "plan";
  browseDetails.setAttribute("aria-expanded", String(panel === "details"));
  browseSource.setAttribute("aria-expanded", String(panel === "source"));
  browseTestPlan.setAttribute("aria-expanded", String(panel === "plan"));
}
graphTab.onclick = () => {
  setPanel(null);
  draw();
};
inspect.onclick = () => browseDetails.click();
function closePanel() {
  const trigger = openPanel === "plan" ? browseTestPlan : openPanel === "source" ? browseSource : browseDetails;
  setPanel(null);
  trigger.focus();
}
byId("close-panel", "button").onclick = closePanel;
let restoreExplorer = false;
function renderGraphMode() {
  const viewingCode = codeGraph !== null;
  byId("browse-insights", "button").hidden = viewingCode;
  if (viewingCode && !quickSearch.hidden) {
    restoreExplorer = !explorerPanel.hidden;
    setExplorer(false);
  } else if (!viewingCode && quickSearch.hidden) {
    setExplorer(restoreExplorer && !compact.matches);
  }
  if (viewingCode) changeBack.hidden = true;
  quickSearch.hidden = viewingCode;
  explorerToggle.hidden = viewingCode;
  byId("focus-search", "button").hidden = viewingCode;
  graphTab.hidden = viewingCode;
  inspect.hidden = viewingCode;
  browseDetails.hidden = viewingCode;
  browseSource.hidden = viewingCode;
  browseTestPlan.hidden = viewingCode || !testPlan;
  codeBack.hidden = !viewingCode;
  sceneFooter.hidden = viewingCode;
  graphSource.hidden = !codeGraph?.fileDependencies;
  dependencyButton.hidden = viewingCode || currentFileId() === undefined;
  draw();
}
document.addEventListener("keydown", (event) => {
  if (event.isComposing || byId("insights", "dialog").open) return;
  if (CSS.supports("selector(:popover-open)") && byId("map-guide", "div").matches(":popover-open")) return;
  const editing = event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement;
  if (!editing && !codeGraph && event.key === "/" && !event.ctrlKey && !event.metaKey) {
    event.preventDefault();
    focusSearch();
  } else if (!codeGraph && (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "b") {
    event.preventDefault();
    explorerToggle.click();
  } else if (event.key === "Escape") {
    if (event.target === elements.search && elements.search.value) return;
    if (codeGraph) closeCodeGraph();
    else if (compact.matches && !explorerPanel.hidden) setExplorer(false);
    else if (openPanel) closePanel();
    else if (zoomedIntoChange()) zoomOutOfChange();
    else return;
    event.preventDefault();
  }
});
const sourceUI = {
  "source-panel": byId("source-panel", "section"),
  "source-title": byId("source-title", "h2"),
  "source-status": byId("source-status", "p"),
  "source-controls": byId("source-controls", "div"),
  "file-query": byId("file-query", "input"),
  "source-file": byId("source-file", "select"),
  "source-symbol": byId("source-symbol", "select"),
  "source-path": byId("source-path", "div"),
  "source-lines": byId("source-lines", "pre"),
};
const sourceFunctions = new Map<string, Map<number, SymbolId | null>>();
for (const id of insights?.functions ?? []) {
  const site = insights?.symbols[id].site;
  if (!site) continue;
  const { path, line } = site;
  const atLine = sourceFunctions.get(path) ?? new Map<number, SymbolId | null>();
  sourceFunctions.set(path, atLine);
  atLine.set(line, atLine.has(line) ? null : id);
}
const sourcePayload = payload("source-snapshot");
const sourceHighlights = payload("source-highlights");
// The generator encodes tree-sitter highlights as `<letter><gap>,<length>`
// runs in base 36, counted in UTF-16 units from the end of the previous run.
const highlightClasses: Record<string, string> = {
  A: "attr",
  C: "comment",
  F: "fn",
  K: "kw",
  L: "label",
  M: "macro",
  N: "const",
  S: "str",
  T: "type",
};
function highlightRuns(encoded: string) {
  const runs: [start: number, end: number, className: string][] = [];
  let at = 0;
  for (const [, letter, gap, length] of encoded.matchAll(/([A-Z])([0-9a-z]+),([0-9a-z]+)/g)) {
    at += parseInt(gap, 36);
    const end = at + parseInt(length, 36);
    runs.push([at, end, "wb-" + highlightClasses[letter]]);
    at = end;
  }
  return runs;
}
// One line of code, split into highlighted spans. A run may cross lines, so
// `cursor` carries the run in progress from one line to the next.
function codeLine(text: string, start: number, end: number, runs: ReturnType<typeof highlightRuns>, cursor: { run: number }) {
  const line = document.createElement("code");
  let at = start;
  while (cursor.run < runs.length && runs[cursor.run][1] <= at) cursor.run++;
  while (at < end) {
    const run = runs[cursor.run];
    if (!run || run[0] >= end) {
      line.append(text.slice(at, end));
      break;
    }
    if (run[0] > at) line.append(text.slice(at, run[0]));
    const stop = Math.min(run[1], end);
    const span = document.createElement("span");
    span.className = run[2];
    span.textContent = text.slice(Math.max(at, run[0]), stop);
    line.append(span);
    at = stop;
    if (stop === run[1]) cursor.run++;
  }
  return line;
}
browseDetails.onclick = () => setPanel(openPanel === "details" ? null : "details");
browseSource.onclick = () => {
  setPanel("source");
  sourceUI["source-title"].focus({ preventScroll: true });
};
browseTestPlan.onclick = () => {
  if (openPanel === "plan") {
    setPanel(null);
    return;
  }
  setPanel("plan");
  byId("panel-title", "h2").focus({ preventScroll: true });
};

function planList(items: (string | Node)[], tag: "ul" | "ol" = "ul") {
  const list = document.createElement(tag);
  for (const value of items) {
    const item = document.createElement("li");
    item.append(value);
    list.append(item);
  }
  return list;
}
// The plan states its reasons in English for the CLI and CI summaries.
// Show the same facts in Japanese, keeping each path or name as code.
const planReasons: [RegExp, (...parts: string[]) => (string | Node)[]][] = [
  [/^changed: (.+)$/, (path) => ["変更したファイル ", planCode(path)]],
  [/^depends on: (.+)$/, (name) => ["変更の影響を受ける依存 ", planCode(name)]],
  [/^workspace dependency changed: (.+)$/, (name) => ["ワークスペース共通の依存を変更 ", planCode(name)]],
  [/^reaches: (.+)$/, (name) => ["変更した定義に届く ", planCode(name)]],
  [
    /^workspace-wide input changed: (.+)$/,
    (path) => ["ワークスペース全体に効く入力を変更 ", planCode(path), "。そのため全テストを実行"],
  ],
  [
    /^could not match the Git line diff to the index: (.+)$/,
    (path) => ["変更行を索引と照合できなかった ", planCode(path), "。そのため全テストを実行"],
  ],
  [
    /^changed outside every definition: (.+)$/,
    (site) => ["関数や型の外（use 文など）を変更 ", planCode(site), "。そのため全テストを実行"],
  ],
  [/^a reached test has no name: (.+)$/, (test) => ["名前を特定できないテストに届いた ", planCode(test)]],
  [
    /^references were not recorded for: (.+)$/,
    (name) => ["参照が記録されていない ", planCode(name), "。そのため全テストを実行"],
  ],
  [
    /^a changed definition reached no runnable test or scenario$/,
    () => ["変更した定義から、実行できるテストや API シナリオに届かなかった。そのため全テストを実行"],
  ],
  [/^route registration changed: (.+)$/, (name) => ["ルート登録を変更 ", planCode(name)]],
  [
    /^(.+) runs all tests, so handlers were not traced$/,
    (name) => [planCode(name), " は全テストを実行するので、ハンドラは辿っていない"],
  ],
  [
    /^a request could not be tied to a handler, and (.+) is affected$/,
    (name) => ["リクエストをハンドラに結びつけられず、", planCode(name), " が影響を受ける"],
  ],
];
function planReason(reason: string) {
  for (const [pattern, render] of planReasons) {
    const match = pattern.exec(reason);
    if (!match) continue;
    const item = document.createElement("span");
    item.append(...render(...match.slice(1)));
    item.title = reason;
    return item;
  }
  return reason;
}
function planCode(value: string) {
  const code = document.createElement("code");
  code.textContent = value;
  return code;
}
function planSymbol(value: string) {
  if (!value.startsWith("rust-analyzer ")) return value;
  const [, , crate, , ...descriptor] = value.split(" ");
  return crate + "::" + descriptor.join(" ");
}
function renderVerificationChecks(checks: PlanReview["checks"]) {
  if (!checks.length) return;
  const selectedCount = checks.filter((check) => check.selected).length;
  byId("test-plan-checks", "details").hidden = false;
  byId("test-plan-checks-title", "summary").textContent =
    "検証ジョブ " + selectedCount + " / " + checks.length + " 件を選定";
  const list = byId("test-plan-checks-list", "ul");
  const inputKinds = { implementation: "実装", specification: "仕様", model: "モデル", build: "ビルド構成" };
  const locations = new Map<string, SourceTarget>();
  for (const [index, files] of Object.entries(sourcePayload)) {
    const manifest = nodes[Number(index)].path;
    const crateDirectory = manifest.slice(0, manifest.lastIndexOf("/") + 1);
    for (const path of Object.keys(files)) {
      const repoPath = (repository_prefix ? repository_prefix + "/" : "") + crateDirectory + path;
      locations.set(repoPath, { crate: Number(index), path, line: 1 });
    }
  }
  for (const check of checks) {
    const item = document.createElement("li");
    const detail = document.createElement("details");
    const summary = document.createElement("summary");
    summary.append(planCode(check.id), check.selected ? " · 実行対象" : " · 入力に変更なし");
    detail.append(summary);
    if (check.invariant) detail.append(planCode(check.invariant));
    if (check.reasons.length) detail.append(planList(check.reasons.map(planCode)));
    if (check.inputs.length) {
      const inputs = planList(
        check.inputs.map((input) => {
          const row = document.createElement("span");
          row.append(inputKinds[input.kind] + " · ", planCode(input.path));
          if (input.symbol) row.append(" · ", planCode(input.symbol));
          const target = locations.get(input.path);
          if (target) {
            const button = document.createElement("button");
            button.type = "button";
            button.textContent = "ソースを開く";
            button.onclick = () => {
              jumpToReference(target);
              sourceUI["source-title"].focus({ preventScroll: true });
            };
            row.append(" ", button);
          }
          return row;
        })
      );
      inputs.setAttribute("aria-label", "検証ジョブの宣言された入力");
      detail.append(inputs);
    }
    item.append(detail);
    list.append(item);
  }
}
function renderPlanEvidence(plan: PlanReview) {
  const details = byId("test-plan-evidence", "details");
  const list = byId("test-plan-evidence-list", "div");
  const rows: (string | Node)[] = [];
  for (const path of plan.documentation ?? []) {
    const row = document.createElement("span");
    row.append("Rustの検証対象から外した文書 ", planCode(path));
    rows.push(row);
  }
  const syntax = { import: "use", module: "mod", impl: "impl" };
  for (const [file, changes] of Object.entries(plan.scopes ?? {})) {
    for (const [line, scope] of Object.entries(changes)) {
      const entry = document.createElement("details");
      const summary = document.createElement("summary");
      summary.append(planCode(file + ":" + line), " の ", syntax[scope.kind],
        " から定義 " + scope.definitions.length + " 件を特定");
      entry.append(summary, planList(scope.definitions.map((name) => planCode(planSymbol(name)))));
      rows.push(entry);
    }
  }
  if (plan.trace) {
    const { baseline_tests, matched_probes, excluded_probes, stale_files } = plan.trace;
    rows.push("テスト " + baseline_tests + " 件の実行記録のうち、コードと一致した記録点 " +
      matched_probes + " 件、除外した記録点 " + excluded_probes + " 件");
    for (const file of stale_files) {
      const row = document.createElement("span");
      row.append("記録時から内容が変わったファイル ", planCode(file));
      rows.push(row);
    }
  }
  details.hidden = !rows.length;
  if (rows.length) list.replaceChildren(planList(rows));
}

function renderTestPlan() {
  if (!testPlan) return;
  const {
    crates,
    scenarios,
    scenario_diagnostics,
    checks,
    uncovered,
    whole_crates,
    narrowed_tests,
    traced_in_whole_crates,
  } = testPlan;
  const executables = crates.reduce((n, crate) => n + (crate.integration?.length ?? 0), 0);
  byId("test-plan-totals", "p").textContent =
    crates.length +
    " クレート（全件実行 " +
    whole_crates +
    "） · 個別選定 " +
    narrowed_tests +
    " テスト" +
    (executables ? " · ファイル単位の結合テスト " + executables + " 本" : "") +
    " · APIシナリオ " +
    scenarios.length +
    " 件 · 選定対象外 " +
    uncovered.length +
    " ファイル" +
    (testPlan.documentation?.length ? " · Rustの対象外とした文書 " + testPlan.documentation.length + " 件" : "") +
    (traced_in_whole_crates ? " · 全件実行のうち参照を辿れたテスト " + traced_in_whole_crates + " 件" : "");
  renderPlanEvidence(testPlan);
  renderVerificationChecks(checks);
  const select = byId("test-plan-crate", "select");
  byId("test-plan-crate-label", "label").hidden = !crates.length;
  for (const [index, crate] of crates.entries()) {
    const mode = crate.all ? "全テスト" : [
      crate.integration?.length ? "結合テスト " + crate.integration.length + " 本" : "",
      crate.tests.length ? "個別 " + crate.tests.length + " 件" : "",
    ].filter(Boolean).join(" · ");
    select.add(new Option(crate.package + " · " + mode, String(index)));
  }
  const detail = byId("test-plan-crate-detail", "div");
  function showCrate() {
    const crate = crates[Number(select.value)];
    if (!crate) return;
    detail.replaceChildren();
    const index = nodes.findIndex((node) => node.name === crate.package);
    if (index !== -1) {
      const graph = document.createElement("button");
      graph.type = "button";
      graph.textContent = "このクレートを3Dで見る";
      graph.onclick = () => {
        elements["structure-view"].value = "all";
        Object.assign(camera, initialCamera);
        choose(index);
        setPanel(null);
        browseTestPlan.focus();
      };
      detail.append(graph);
    }
    if (crate.features.length) {
      const features = document.createElement("p");
      features.append("有効にするfeature ", planCode(crate.features.join(", ")));
      detail.append(features);
    }
    if (crate.integration?.length) {
      const targets = document.createElement("p");
      targets.append("結合テストをファイル単位で実行 ", planCode(crate.integration.join(", ")));
      detail.append(targets);
    }
    if (crate.reasons.length) detail.append(planList(crate.reasons.map(planReason)));
    if (crate.tests.length) {
      const heading = document.createElement("h3");
      heading.textContent = crate.all ? "参照を辿れたテスト" : "選定したテスト";
      detail.append(
        heading,
        planList(
          crate.tests.map((test) => {
            const path = crate.test_paths[test];
            if (!Array.isArray(path) || !path.length) return planCode(test);
            const trace = document.createElement("details");
            const summary = document.createElement("summary");
            summary.append(planCode(test));
            const steps = planList(
              path.map((value) => planCode(planSymbol(value))),
              "ol"
            );
            steps.setAttribute("aria-label", "変更した定義からテストへの参照経路");
            trace.append(summary, steps);
            return trace;
          })
        )
      );
    }
  }
  select.onchange = showCrate;
  showCrate();
  const scenarioList = byId("test-plan-scenarios-list", "ul");
  byId("test-plan-scenarios", "details").hidden = !scenarios.length;
  byId("test-plan-scenarios-title", "summary").textContent = "選定したAPIシナリオ " + scenarios.length + " 件";
  for (const scenario of scenarios) {
    const row = document.createElement("li");
    row.append(planCode(scenario.path), planList(scenario.reasons.map(planReason)));
    scenarioList.append(row);
  }
  const diagnosticsList = byId("test-plan-diagnostics-list", "ul");
  byId("test-plan-diagnostics", "details").hidden = !scenario_diagnostics.length;
  byId("test-plan-diagnostics-title", "summary").textContent =
    "APIシナリオの診断 " + scenario_diagnostics.length + " 件";
  for (const diagnostic of scenario_diagnostics) {
    const row = document.createElement("li");
    row.append(
      planCode(diagnostic.issue),
      " · " + diagnostic.scenarios.length + " ファイル",
      planList(diagnostic.scenarios.map((path) => planCode(path)))
    );
    diagnosticsList.append(row);
  }
  const uncoveredList = byId("test-plan-uncovered-list", "ul");
  byId("test-plan-uncovered", "details").hidden = !uncovered.length;
  byId("test-plan-uncovered-title", "summary").textContent = "選定対象外のファイル " + uncovered.length + " 件";
  for (const path of uncovered) {
    const row = document.createElement("li");
    row.append(planCode(path));
    uncoveredList.append(row);
  }
}
let sourceCrate: number | null = null;
let sourceFiles: Record<string, string> = {};
const codeRelations = byId("code-relations", "details");
const symbolQuery = byId("symbol-query", "input");
const symbolTarget = byId("symbol-target", "select");
const symbolLinks = byId("symbol-links", "div");
const declaration =
  /^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|unsafe|const)\s+)*(fn|struct|enum|trait|type|mod|const|static)\s+([A-Za-z_][A-Za-z0-9_]*)/;
let declarations: DeclarationSite[] = [];
function indexDeclarations() {
  declarations = [];
  for (const [path, source] of Object.entries(sourceFiles)) {
    source.split("\n").forEach((line, index) => {
      const match = line.match(declaration);
      if (match) declarations.push({ path, line: index + 1, kind: match[1], name: match[2] });
    });
  }
  declarations.sort((a, b) => a.name.localeCompare(b.name) || a.path.localeCompare(b.path) || a.line - b.line);
}
function showLine(path: string, line: number) {
  if (sourceUI["source-file"].value !== path) {
    sourceUI["file-query"].value = "";
    filterFiles();
    sourceUI["source-file"].value = path;
    renderFile();
  }
  sourceUI["source-lines"].querySelector(".active")?.classList.remove("active");
  const row = document.getElementById("source-line-" + line);
  if (!row) return;
  row.classList.add("active");
  row.scrollIntoView({ block: "nearest", inline: "nearest" });
}
function filterDeclarations() {
  const query = symbolQuery.value.trim().toLowerCase();
  const previous = symbolTarget.value;
  symbolTarget.replaceChildren(new Option("宣言を選択…", ""));
  let shown = 0;
  let total = 0;
  declarations.forEach((item, index) => {
    if (query && !(item.name + " " + item.path).toLowerCase().includes(query)) return;
    total++;
    if (shown >= 250 && String(index) !== previous) return;
    symbolTarget.add(new Option(item.kind + " " + item.name + " · " + item.path + ":" + item.line, String(index)));
    shown++;
  });
  symbolTarget.value = previous;
  if (symbolTarget.selectedIndex < 0) symbolTarget.value = "";
  if (!symbolTarget.value)
    symbolLinks.textContent =
      total > shown ? total + " 件中 " + shown + " 件を表示。名前かパスで絞り込めます。" : total + " 件の宣言";
}
function showReferences() {
  if (symbolTarget.value === "") {
    filterDeclarations();
    return;
  }
  const item = declarations[Number(symbolTarget.value)];
  const identifier = new RegExp("\\b" + item.name + "\\b");
  symbolLinks.replaceChildren();
  function locationButton(path: string, line: number, label: string) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.onclick = () => showLine(path, line);
    return button;
  }
  symbolLinks.append(locationButton(item.path, item.line, "宣言 · " + item.path + ":" + item.line));
  const graphButton = document.createElement("button");
  graphButton.type = "button";
  graphButton.textContent = "この宣言の参照を3Dで見る";
  graphButton.onclick = () => openCodeGraph(item.path, item);
  symbolLinks.append(" ", graphButton);
  const indexed = indexedReferences(sourceCrate, item.path, item.line);
  const label = document.createElement("p");
  const list = document.createElement("ul");
  if (indexed) {
    label.textContent =
      "Pion / SCIP で解決した参照 " + indexed.length + " 行" + (indexed.length > 100 ? "（先頭100件）" : "");
    for (const reference of indexed.slice(0, 100)) {
      const row = document.createElement("li");
      const button = locationButton(reference.path, reference.line, reference.label);
      button.onclick = () => jumpToReference(reference);
      row.append(button);
      list.append(row);
    }
    symbolLinks.append(label, list);
    return;
  }
  const declarationSites = new Set(
    declarations.filter((entry) => entry.name === item.name).map((entry) => entry.path + ":" + entry.line)
  );
  let count = 0;
  for (const [path, source] of Object.entries(sourceFiles)) {
    source.split("\n").forEach((line, index) => {
      const number = index + 1;
      if (!identifier.test(line) || declarationSites.has(path + ":" + number)) return;
      count++;
      if (count > 100) return;
      const row = document.createElement("li");
      row.append(locationButton(path, number, path + ":" + number + " · " + line.trim().slice(0, 160)));
      list.append(row);
    });
  }
  label.textContent =
    "参照候補 " +
    count +
    " 行" +
    (count > 100 ? "（先頭100件）" : "") +
    " · 識別子の一致。別スコープの同名項目やコメントも含みます。";
  symbolLinks.append(label, list);
}
symbolQuery.oninput = filterDeclarations;
symbolTarget.onchange = showReferences;

function openSource(index: number | null) {
  if (index === sourceCrate) return;
  sourceCrate = index;
  if (index === null && openPanel === "source") setPanel(null);
  sourceUI["source-controls"].hidden = true;
  codeOpen.disabled = true;
  dependencyButton.hidden = true;
  sourceDependencyButton.hidden = true;
  sourceMetrics.hidden = true;
  sourceUI["source-lines"].hidden = true;
  sourceUI["source-path"].textContent = "";
  byId("source-review-hint", "p").hidden = true;
  sourceUI["file-query"].value = "";
  sourceFiles = index === null ? {} : sourcePayload[index] ?? {};
  renderFiles();
  revealCrate();
  declarations = [];
  codeRelations.hidden = true;
  symbolQuery.value = "";
  symbolTarget.replaceChildren();
  symbolLinks.replaceChildren();
  if (index === null) return;
  sourceUI["source-title"].textContent = nodes[index].name + " のソースコード";
  const count = fileRows.size;
  if (!count) {
    sourceUI["source-status"].textContent = "収録されたRustファイルはありません。";
    return;
  }
  indexDeclarations();
  filterDeclarations();
  codeRelations.hidden = false;
  sourceUI["source-status"].textContent = count + " Rust ファイル";
  sourceUI["source-controls"].hidden = false;
  filterFiles();
}
function filterFiles() {
  const select = sourceUI["source-file"];
  const previous = select.value;
  const query = sourceUI["file-query"].value.trim().toLowerCase();
  const paths = Object.keys(sourceFiles)
    .filter((path) => path.toLowerCase().includes(query))
    .sort();
  select.replaceChildren(...paths.map((path) => new Option(path, path)));
  select.value = paths.includes(previous)
    ? previous
    : (["src/lib.rs", "src/main.rs"].find((path) => paths.includes(path)) ?? paths[0] ?? "");
  renderFile();
}
function renderFile() {
  highlightFile();
  const path = sourceUI["source-file"].value;
  const viewer = sourceUI["source-lines"];
  const symbols = sourceUI["source-symbol"];
  symbols.replaceChildren(new Option("宣言…", ""));
  viewer.replaceChildren();
  viewer.hidden = !path;
  codeOpen.disabled = !path;
  sourceDependencyButton.hidden = !path || currentFileId() === undefined;
  dependencyButton.hidden = codeGraph !== null || sourceDependencyButton.hidden;
  sourceUI["source-path"].textContent =
    path && sourceCrate != null
      ? nodes[sourceCrate].path.replace(/Cargo[.]toml$/, "") + path
      : "一致するファイルがありません。";
  highlightProblem();
  const module = currentModule();
  sourceMetrics.hidden = !module;
  if (module) {
    sourceMetrics.style.setProperty("--tint", cohesionColor(module.cohesion_percent));
    sourceMetrics.textContent = cohesionText(module) + "  ·  " + impactText(module);
  }
  const atLine = sourceFunctions.get(sourceUI["source-path"].textContent);
  byId("source-review-hint", "p").hidden = !atLine;
  if (!path) return;
  const fragment = document.createDocumentFragment();
  const text = sourceFiles[path];
  const runs = highlightRuns((sourceCrate != null && sourceHighlights[sourceCrate]?.[path]) || "");
  const cursor = { run: 0 };
  let offset = 0;
  text.split("\n").forEach((line, index) => {
    const number = index + 1;
    const row = document.createElement("span");
    row.className = "source-line";
    row.id = "source-line-" + number;
    const fn = atLine?.get(number);
    const gutter = document.createElement(fn == null ? "span" : "button");
    gutter.className = "source-number";
    gutter.textContent = String(number);
    if (fn == null || !insights || !(gutter instanceof HTMLButtonElement))
      gutter.setAttribute("aria-hidden", "true");
    else {
      gutter.type = "button";
      gutter.dataset.reviewFunction = String(fn);
      gutter.title = insights.symbols[fn].name + " の影響範囲を確認";
      gutter.setAttribute("aria-label", number + " 行目 · " + gutter.title);
      gutter.setAttribute("aria-haspopup", "dialog");
    }
    row.append(gutter, codeLine(text, offset, offset + line.length, runs, cursor));
    offset += line.length + 1;
    fragment.append(row);
    const match = line.match(declaration);
    if (match) symbols.add(new Option(match[1] + " " + match[2] + " (" + number + "行)", String(number)));
  });
  viewer.append(fragment);
  viewer.scrollTop = 0;
  viewer.scrollLeft = 0;
}
sourceUI["file-query"].oninput = filterFiles;
sourceUI["source-file"].onchange = renderFile;
sourceUI["source-symbol"].onchange = () => {
  if (!sourceUI["source-symbol"].value) return;
  const line = Number(sourceUI["source-symbol"].value);
  const path = sourceUI["source-file"].value;
  const index = declarations.findIndex((item) => item.path === path && item.line === line);
  if (index >= 0) {
    codeRelations.open = true;
    symbolQuery.value = "";
    if (![...symbolTarget.options].some((option) => option.value === String(index))) {
      const item = declarations[index];
      symbolTarget.add(new Option(item.kind + " " + item.name + " · " + path + ":" + line, String(index)));
    }
    symbolTarget.value = String(index);
    showReferences();
  }
  showLine(path, line);
};
let analysis: ReturnType<typeof traverse> | null = null;
let routeEnd: number | null = null;
let routeNodes = new Set<number>();
function activeEdges() {
  return elements.kind.value === "all" ? edges : edges.filter((edge) => edge[2].includes("normal"));
}
function traverse(start: number, mode: string, dependencies: CrateEdge[]) {
  const reverse = mode === "impact";
  const adjacent = new Map<number, number[]>();
  for (const [from, to] of dependencies) {
    const [parent, child] = reverse ? [to, from] : [from, to];
    if (!adjacent.has(parent)) adjacent.set(parent, []);
    adjacent.get(parent)!.push(child);
  }
  const parents = new Map<number, number | null>([[start, null]]);
  const distance = new Map([[start, 0]]);
  const queue = [start];
  for (let cursor = 0; cursor < queue.length; cursor++) {
    const parent = queue[cursor];
    for (const child of adjacent.get(parent) ?? []) {
      if (parents.has(child)) continue;
      parents.set(child, parent);
      distance.set(child, distance.get(parent)! + 1);
      queue.push(child);
    }
  }
  return { parents, distance, queue, reverse };
}
function selectedRoute() {
  const route = [];
  for (let index: number | null | undefined = routeEnd; index != null; index = analysis?.parents.get(index))
    route.unshift(index);
  return route;
}
function appendText(tag: keyof HTMLElementTagNameMap, value: string) {
  const element = document.createElement(tag);
  element.textContent = value;
  elements.details.append(element);
  return element;
}
function renderAnalysis(analysis: ReturnType<typeof traverse>) {
  const route = selectedRoute();
  const direct = [...analysis.distance.values()].filter((distance) => distance === 1).length;
  const count = analysis.queue.length - 1;
  appendText("h3", analysis.reverse ? "静的な変更影響" : "間接依存を含む依存先");
  appendText("p", count + " クレート（直接 " + direct + "、間接 " + (count - direct) + "）");
  const byGroup = new Map<string, number>();
  for (const index of analysis.queue.slice(1)) {
    const group = nodes[index].group;
    byGroup.set(group, (byGroup.get(group) ?? 0) + 1);
  }
  if (count)
    appendText(
      "p",
      [...byGroup]
        .sort((a, b) => b[1] - a[1])
        .map(([group, total]) => group + " " + total)
        .join("  ·  ")
    );
  if (!route.length) return;
  appendText("h3", "最短経路 · " + (route.length - 1) + " ホップ");
  const list = appendText("ol", "");
  for (const index of route) {
    const item = document.createElement("li");
    item.textContent = nodes[index].name;
    list.append(item);
  }
}
const radians = (degrees: number) => (degrees * Math.PI) / 180;

groups.forEach((group) => {
  const count = nodes.filter((node) => node.group === group).length;
  const label = group + " (" + count + ")";
  elements.group.add(new Option(label, group));
  const key = document.createElement("span");
  key.style.setProperty("--color", colors[group]);
  key.textContent = label;
  elements.legend.append(key);
});
function updateOptions() {
  const query = elements.search.value.trim().toLowerCase();
  matches = new Set(
    nodes.flatMap((node, index) =>
      (!elements.group.value || node.group === elements.group.value) &&
      (node.name + " " + node.path).toLowerCase().includes(query)
        ? [index]
        : []
    )
  );
  elements.crate.replaceChildren(new Option("選択…", ""));
  for (const index of matches) elements.crate.add(new Option(nodes[index].name, String(index)));
  if (selected != null && !matches.has(selected)) selected = null;
  renderCrates();
  renderSelection();
}
function choose(index: number | null) {
  if (index !== null && !matches.has(index)) {
    elements.group.value = "";
    elements.search.value = "";
    updateOptions();
  }
  selected = index;
  renderSelection();
}
function renderSelection() {
  elements.crate.value = String(selected ?? "");
  openSource(selected);
  browseSource.disabled = selected === null;
  byId("selection-stats", "span").textContent = selected === null
    ? "未選択"
    : nodes[selected].name;
  const mode = elements.mode.value;
  analysis = selected !== null && mode !== "direct" ? traverse(selected, mode, activeEdges()) : null;
  if (!analysis || routeEnd == null || !analysis.parents.has(routeEnd) || routeEnd === selected) routeEnd = null;
  routeNodes = new Set(analysis ? selectedRoute() : []);
  elements["route-label"].hidden = !analysis || analysis.queue.length < 2;
  elements.route.replaceChildren(new Option("終点を選択…", ""));
  if (analysis) {
    for (const index of analysis.queue.slice(1)) {
      elements.route.add(
        new Option(nodes[index].name + " · " + analysis.distance.get(index) + " ホップ", String(index))
      );
    }
  }
  elements.route.value = String(routeEnd ?? "");
  const title = document.createElement("h2");
  title.textContent = selected === null ? "クレート詳細" : nodes[selected].name;
  elements.details.replaceChildren(title);
  if (selected === null) {
    const text = document.createElement("p");
    text.textContent = matches.size + " 件表示。クレートを選ぶと依存関係を確認できます。";
    elements.details.append(text);
  } else {
    const path = document.createElement("code");
    path.textContent = nodes[selected].path;
    elements.details.append(path);
    const browse = document.createElement("p");
    const link = document.createElement("a");
    link.href = "#source-panel";
    link.textContent = "ソースコードを見る";
    link.onclick = (event) => {
      event.preventDefault();
      browseSource.click();
    };
    browse.append(link);
    elements.details.append(browse);
    if (analysis) {
      renderAnalysis(analysis);
      draw();
      return;
    }
    for (const [label, from, to] of [
      ["依存先", 0, 1],
      ["依存元", 1, 0],
    ] as const) {
      const heading = document.createElement("h3");
      const related = activeEdges().filter((edge) => edge[from] === selected);
      heading.textContent = label + " (" + related.length + ")";
      elements.details.append(heading);
      const list = document.createElement("ul");
      for (const edge of related) {
        const item = document.createElement("li");
        const button = document.createElement("button");
        button.textContent = nodes[edge[to]].name;
        button.onclick = () => choose(edge[to]);
        item.append(button, " " + edge[2].map((kind) => kindLabels[kind]).join("・"));
        list.append(item);
      }
      elements.details.append(list);
    }
  }
  draw();
}
function draw() {
  hideTooltip();
  visiblePoints = [];
  visibleFilePoints = [];
  visibleChangeCrates = [];
  visibleDirectories = [];
  visibleReviewEdges = [];
  visibleEdges = [];
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  if (!width || !height) return;
  const zoom = Math.round(codeGraph ? localZoom : camera.zoom) + "%";
  if (zoomLevel.value !== zoom) zoomLevel.value = zoom;
  const view = elements["structure-view"];
  const path = codeGraph ? codeGraph.root.label
    : view.value === "changes"
      ? [
          changeCrate.value ? nodes[Number(changeCrate.value)].name : "ワークスペース",
          changeFile.value ? changeFile.selectedOptions[0].text : view.selectedOptions[0].text,
        ].join("  ›  ")
      : [
          selected === null ? "ワークスペース" : nodes[selected].name,
          elements.mode.selectedOptions[0].text,
          view.selectedOptions[0].text,
        ].join("  ›  ");
  if (graphPath.textContent !== path) graphPath.title = graphPath.textContent = path;
  const scale = (Math.min(width, height) * (codeGraph ? 0.28 * localZoom : 0.22 * camera.zoom)) / 100;
  const changeView = !codeGraph && view.value === "changes";
  const changeScope = changeView ? currentChangeScope() : null;
  const focalLength = codeGraph ? 3.8 : changeScope?.space ? GALAXY_FOCAL : 6.8;
  const panX = codeGraph ? 0 : camera.panX;
  const panY = codeGraph ? 0 : camera.panY;
  const yaw = radians(camera.yaw);
  const pitch = radians(camera.pitch);
  const ratio = window.devicePixelRatio || 1;
  if (canvas.width !== Math.round(width * ratio) || canvas.height !== Math.round(height * ratio)) {
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
  } else if (ctx.reset) {
    ctx.reset();
  } else {
    canvas.width = canvas.width;
  }
  ctx.scale(ratio, ratio);
  const [cosYaw, sinYaw] = [Math.cos(yaw), Math.sin(yaw)];
  const [cosPitch, sinPitch] = [Math.cos(pitch), Math.sin(pitch)];
  function project(x: number, y: number, z: number) {
    const across = x * cosYaw - z * sinYaw;
    const depth = x * sinYaw + z * cosYaw;
    const vertical = y * cosPitch - depth * sinPitch;
    const distance = y * sinPitch + depth * cosPitch;
    const perspective = focalLength / (focalLength - distance);
    // Translate the camera in world space. Foreground stars travel farther
    // across the screen than the background while the user drags.
    const parallax = changeScope?.space ? perspective : 1;
    return {
      x: width / 2 + panX * parallax + across * scale * perspective,
      y: height / 2 + panY * parallax - vertical * scale * perspective,
      distance,
      perspective,
    };
  }
  if (codeGraph) {
    drawCodeGraph(codeGraph, project, width, height);
    return;
  }
  const { cratePositions } = workspaceFileGraph;
  changeFileLabel.hidden = !changeView || !workspaceFileGraph.changed.size;
  graphSettings.classList.toggle("reviewing", changeView);
  changeBack.hidden = !zoomedIntoChange();
  const backText = changeFile.value && changeCrate.value ? "← クレートに戻る" : "← 全体に戻る";
  if (changeBack.textContent !== backText) changeBack.textContent = backText;
  changeCrateLabel.hidden = !changeView || changeCrate.options.length < 3;
  changeEdgeLabel.hidden = !changeView || !dependency_changes;
  mapHelp.hidden = changeView;
  viewHelp.hidden = !changeView;
  changeSummary.hidden = !changeView;
  if (changeScope && changeSummary.dataset.scope !== changeScope.key) {
    changeSummary.dataset.scope = changeScope.key;
    const { changed, affected, changeConnections } = changeScope;
    const missing = changed_rust_paths.length - workspaceFileGraph.changed.size;
    const added = changeConnections.filter((edge) => edge[2] === "added").length;
    const removed = changeConnections.filter((edge) => edge[2] === "removed").length;
    changeSummary.textContent =
      changed.size || affected.size
        ? "変更 " + changed.size + " ファイル · " + changeConnections.length + " 本"
        : "マップに表示できる変更Rustファイルがありません。";
    if (!workspaceFileGraph.changed.size && affected.size)
      changeSummary.textContent = "変更なし · " + affected.size + " ファイル · " + changeConnections.length + " 本";
    if (workspaceFileGraph.changed.size) changeSummary.textContent += dependency_changes
      ? " ｜ 緑は追加 " + added + " 本、赤の破線は削除 " + removed + " 本、青は現在の周辺依存"
      : " ｜ 青は依存元、緑は依存先。増減の比較には --base-scip が必要です";
    if (missing) changeSummary.textContent += " ｜ スナップショットにない変更 " + missing + " 件";
    if (changeScope.summary)
      changeSummary.textContent +=
        " ｜ 銀河はクレートです。暗い星はファイル、明るい星は変更ファイル、依存の多いクレートほど近く、他に依存する側ほど上、依存される側ほど下にあります。銀河にカーソルを乗せると依存の流れ、押すと中のファイルを表示します";
    else if (changeScope.space)
      changeSummary.textContent +=
        " ｜ 星座はディレクトリ（深いほど下）。内部参照の比率が高いほど星が密集します。明るい星は変更ファイル（大きいほど依存が多い）、外側の紫の星は他のクレート。水色の線はクレート内、緑は依存先、青は依存元。星にカーソルを乗せるとその線だけ、Esc で全体に戻る";
    else if (changeConnections.length > DENSE_EDGES)
      changeSummary.textContent +=
        " ｜ 線が多いので薄く描き、名前は依存の多い " + DENSE_LABELS + " ファイルだけ出しています。「変更ファイル」で 1 つ選ぶと、その線だけになります";
  }
  if (changeScope?.space) {
    drawChangedFiles(project, changeScope);
    return;
  }
  const neighborhood = new Set(analysis ? analysis.queue : [selected]);
  for (const [from, to] of activeEdges()) {
    if (from === selected) neighborhood.add(to);
    if (to === selected) neighborhood.add(from);
  }
  points = cratePositions.map((position, index) => ({ ...project(...position), index }));
  function line(a: Point, b: Point, color: string, opacity: number, dashed = false) {
    ctx.globalAlpha = opacity;
    ctx.strokeStyle = color;
    ctx.setLineDash(dashed ? [4, 4] : []);
    ctx.beginPath();
    ctx.moveTo(a.x, a.y);
    ctx.lineTo(b.x, b.y);
    ctx.stroke();
  }
  const floor = -1.4;
  const gridExtent = 3;
  for (let i = -4; i <= 4; i++) {
    const coordinate = (i * gridExtent) / 4;
    const opacity = i === 0 ? 0.34 : Math.abs(i) === 4 ? 0.26 : 0.14;
    line(project(-gridExtent, floor, coordinate), project(gridExtent, floor, coordinate), "#7399bf", opacity);
    line(project(coordinate, floor, -gridExtent), project(coordinate, floor, gridExtent), "#7399bf", opacity);
  }
  drawWorkspaceFiles(project, changeScope);
  if (!changeView && selected !== null) {
    const [x, , z] = cratePositions[selected];
    const foot = project(x, floor, z);
    line(foot, points[selected], "#a9d2ff", 0.65, true);
    ctx.globalAlpha = 0.7;
    ctx.fillStyle = "#a9d2ff";
    ctx.beginPath();
    ctx.ellipse(foot.x, foot.y, 5, 2, 0, 0, Math.PI * 2);
    ctx.fill();
  }
  for (const edge of elements["structure-view"].value === "all" ? activeEdges() : []) {
    const [from, to] = edge;
    if (analysis && selected != null) {
      const [parent, child] = analysis.reverse ? [to, from] : [from, to];
      if (analysis.parents.get(child) === parent) {
        visibleEdges.push(edge);
        const onRoute = routeNodes.has(parent) && routeNodes.has(child);
        line(
          points[from],
          points[to],
          onRoute ? "#fff2a8" : colors[nodes[selected].group],
          onRoute ? 1 : routeNodes.size ? 0.18 : 0.52,
          analysis.reverse
        );
      }
      continue;
    }
    const related = selected != null && (from === selected || to === selected);
    if (!related && (selected !== null || !matches.has(from) || !matches.has(to))) continue;
    visibleEdges.push(edge);
    const color = related && selected != null ? colors[nodes[selected].group] : "#91a9c7";
    line(points[from], points[to], color, related ? 0.92 : 0.16, to === selected);
  }
  for (const point of [...points].sort((a, b) => a.distance - b.distance)) {
    const { index } = point;
    if (
      changeScope
        ? !changeScope.affectedCrates.has(index)
        : !matches.has(index) && !neighborhood.has(index)
    )
      continue;
    const highlighted = index === selected;
    const opacity = changeView
      ? 0.28
      : highlighted
        ? 1
        : depthLight(point.distance) * (selected === null || neighborhood.has(index) ? 1 : 0.32);
    const color = routeNodes.has(index) ? "#fff2a8" : colors[nodes[index].group];
    const radius = markerRadius(point, highlighted ? 9 : 5.5);
    if (!changeView) visiblePoints.push({ ...point, radius });
    drawMarker(point, radius, color, opacity, !changeView && highlighted);
  }
  if (!changeView) {
    const connected = new Set<number>();
    for (const [from, to] of visibleEdges) {
      if (from === selected) connected.add(to);
      if (to === selected) connected.add(from);
    }
    ctx.globalAlpha = 1;
    ctx.lineWidth = 3;
    ctx.lineJoin = "round";
    ctx.strokeStyle = "#0b1321";
    const occupied: { left: number; right: number; top: number; bottom: number }[] = [];
    const neighbors = [...connected].sort(
      (a, b) => Number(routeNodes.has(b)) - Number(routeNodes.has(a)) || points[b].distance - points[a].distance
    );
    const clusters = visiblePoints
      .filter(
        ({ index }) =>
          index !== selected &&
          !connected.has(index) &&
          (camera.zoom >= 150 || workspaceFileGraph.crateFiles[index].length >= 8)
      )
      .sort((a, b) => workspaceFileGraph.crateFiles[b.index].length - workspaceFileGraph.crateFiles[a.index].length)
      .map((point) => point.index);
    const ordered = [...(selected === null ? [] : [selected]), ...neighbors, ...clusters];
    for (const index of ordered) {
      const point = points[index];
      const { x, y } = point;
      if (x < 0 || x > width || y < 0 || y > height) continue;
      const name = nodes[index].name;
      const active = index === selected;
      const fontSize = labelFontSize(point, active ? 15 : 12);
      ctx.font = (active ? "600 " : "") + fontSize + "px system-ui";
      ctx.fillStyle = active ? "#f3f7fd" : connected.has(index) ? "#d3def0" : colors[nodes[index].group];
      const offset = markerRadius(point, active ? 9 : 5.5) + 5;
      const labelWidth = Math.min(ctx.measureText(name).width, width - 12);
      const labelHeight = Math.ceil(fontSize * 1.25);
      const options = [
        [x + offset, y - offset],
        [x - offset - labelWidth, y - offset],
        [x + offset, y + offset + labelHeight / 2],
        [x - offset - labelWidth, y + offset + labelHeight / 2],
      ];
      const placements = options.map(([left, baseline]) => ({
        left: Math.max(6, Math.min(left, width - labelWidth - 6)),
        bottom: Math.max(labelHeight, Math.min(baseline, height - 4)),
      }));
      const placement = placements.find(({ left, bottom }) =>
        occupied.every(
          (other) =>
            left + labelWidth + 4 < other.left ||
            left > other.right + 4 ||
            bottom + 3 < other.top ||
            bottom - labelHeight > other.bottom + 3
        )
      );
      if (!placement) continue;
      const { left, bottom } = placement;
      occupied.push({ left, bottom, right: left + labelWidth, top: bottom - labelHeight });
      ctx.strokeText(name, left, bottom, width - 12);
      ctx.fillText(name, left, bottom, width - 12);
    }
  }
}
// Make the canvas measurable before the selected view frames its files.
graphSettings.addEventListener("change", () => {
  if (openPanel === "source") setPanel(null);
  if (compact.matches) setExplorer(false);
}, { capture: true });
elements.mode.onchange = () => {
  routeEnd = null;
  renderSelection();
};
elements.kind.onchange = renderSelection;
elements["structure-view"].onchange = () => {
  Object.assign(camera, initialCamera);
  if (elements["structure-view"].value === "changes") fitChangeView();
  else draw();
};
elements.route.onchange = () => {
  routeEnd = elements.route.value === "" ? null : Number(elements.route.value);
  renderSelection();
};
elements.group.onchange = updateOptions;
elements.search.oninput = () => {
  setExplorer(true);
  updateOptions();
};
elements.search.onkeydown = (event) => {
  if (event.isComposing || event.key !== "Enter") return;
  const query = elements.search.value.trim().toLowerCase();
  const first = [...matches].find((i) => nodes[i].name.toLowerCase() === query) ?? matches.values().next().value;
  if (first === undefined) return;
  // The same Enter key must not activate the row that receives focus below.
  event.preventDefault();
  choose(first);
  if (compact.matches) {
    setExplorer(false);
    graphTab.focus();
  } else {
    crateRows.get(first)?.focus();
  }
};
elements.crate.onchange = () => choose(elements.crate.value === "" ? null : Number(elements.crate.value));
byId("zoom-in", "button").onclick = () => { zoomBy(1.2); draw(); };
byId("zoom-out", "button").onclick = () => { zoomBy(1 / 1.2); draw(); };
byId("reset-view", "button").onclick = () => {
  Object.assign(camera, initialCamera);
  localZoom = 100;
  if (!codeGraph && elements["structure-view"].value === "changes") fitChangeView();
  else draw();
};
function orbit(horizontal: number, vertical: number) {
  const yaw = camera.yaw + horizontal;
  camera.yaw = ((((yaw + 180) % 360) + 360) % 360) - 180;
  camera.pitch = Math.max(-80, Math.min(80, camera.pitch + vertical));
}
// Zoom around `at`, a point on the canvas, so what is under the pointer stays put.
function zoomBy(factor: number, at?: Point & { perspective?: number }) {
  if (codeGraph) {
    localZoom = Math.max(60, Math.min(220, localZoom * factor));
    return;
  }
  const before = camera.zoom;
  camera.zoom = Math.max(45, Math.min(700, camera.zoom * factor));
  if (!at) return;
  const scale = camera.zoom / before;
  const depth = elements["structure-view"].value === "changes" && currentChangeScope().space
    ? at.perspective ?? galaxyAt(at.x, at.y)?.perspective ?? filePointAt(at.x, at.y)?.perspective ?? 1
    : 1;
  const x = (at.x - canvas.clientWidth / 2) / depth;
  const y = (at.y - canvas.clientHeight / 2) / depth;
  camera.panX = x - (x - camera.panX) * scale;
  camera.panY = y - (y - camera.panY) * scale;
}
canvas.addEventListener(
  "wheel",
  (event) => {
    event.preventDefault();
    if (animationFrame) stopCameraMotion();
    const units = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? canvas.clientHeight : 1;
    const rect = canvas.getBoundingClientRect();
    if (event.ctrlKey || event.metaKey) {
      zoomBy(Math.exp(-event.deltaY * units * 0.004), { x: event.clientX - rect.left, y: event.clientY - rect.top });
    } else if (event.shiftKey && !codeGraph) {
      camera.panX -= event.deltaX * units;
      camera.panY -= event.deltaY * units;
    } else {
      // Scrolling, or a two-finger swipe on a trackpad, turns the view.
      orbit(-event.deltaX * units * 0.2, -event.deltaY * units * 0.2);
    }
    drawOrbit();
  },
  { passive: false }
);
function pointerFrame() {
  const [first, second] = pointers.values();
  if (!second) return { ...first, distance: 0 };
  return {
    x: (first.x + second.x) / 2,
    y: (first.y + second.y) / 2,
    distance: Math.hypot(first.x - second.x, first.y - second.y),
  };
}
canvas.onpointerdown = (event) => {
  if (event.pointerType === "mouse" && event.button > 2) return;
  hideTooltip();
  canvas.setPointerCapture(event.pointerId);
  pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
  if (!gesture) {
    const frame = pointerFrame();
    gesture = { start: frame, previous: frame, moved: false, turn: event.button !== 0 };
  } else {
    gesture.previous = pointerFrame();
    gesture.moved = true;
  }
};
canvas.onpointermove = (event) => {
  if (!gesture) {
    if (animationFrame && galaxyAt(event.offsetX, event.offsetY)) stopCameraMotion();
    if (!movingCamera && event.pointerType !== "touch") showTooltip(event);
    return;
  }
  if (!pointers.has(event.pointerId)) return;
  pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
  const frame = pointerFrame();
  if (Math.hypot(frame.x - gesture.start.x, frame.y - gesture.start.y) > 4) gesture.moved = true;
  if (!gesture.moved) return;
  const { previous } = gesture;
  const dx = frame.x - previous.x;
  const dy = frame.y - previous.y;
  // Grabbing moves the view; two fingers, a right drag or a drag in a
  // file's own graph turns it.
  if (codeGraph || gesture.turn || pointers.size > 1 || event.shiftKey) {
    orbit(dx * 0.55, dy * 0.38);
  } else {
    camera.panX += dx;
    camera.panY += dy;
  }
  if (previous.distance > 5 && frame.distance > 5) zoomBy(frame.distance / previous.distance);
  gesture.previous = frame;
  drawOrbit();
};
function finishPointer(event: PointerEvent, selectPoint: boolean) {
  if (!pointers.delete(event.pointerId) || !gesture) return;
  if (pointers.size) {
    gesture.previous = pointerFrame();
    return;
  }
  if (gesture && !gesture.moved && !gesture.turn && selectPoint) {
    const rect = canvas.getBoundingClientRect();
    const x = event.clientX - rect.left;
    const y = event.clientY - rect.top;
    const nearby = visiblePoints.filter(
      (point) =>
        (codeGraph || matches.has(point.index)) &&
        Math.hypot(point.x - x, point.y - y) < (codeGraph ? Math.max(12, point.radius + 3) : point.radius + 3)
    );
    const crate = codeGraph ? undefined : galaxyAt(x, y);
    const file = !codeGraph && !nearby.length && !crate ? filePointAt(x, y)?.file : null;
    if (crate) {
      gesture = null;
      hoveredGalaxy = null;
      flyInto(crate.index, crate);
      return;
    }
    nearby.sort((a, b) => b.distance - a.distance);
    if (nearby.length && codeGraph) {
      activateCodeNode(nearby[0].index);
    } else if (nearby.length) {
      choose(nearby[0].index);
    } else if (file && !file.removed) {
      jumpToReference(file);
    }
  }
  gesture = null;
}
canvas.onpointerup = (event) => finishPointer(event, true);
canvas.oncontextmenu = (event) => event.preventDefault();
// Double-click brings the view back to the centre.
canvas.ondblclick = () => {
  if (codeGraph) return;
  Object.assign(camera, { panX: 0, panY: 0 });
  if (elements["structure-view"].value === "changes") fitChangeView();
  else draw();
};
canvas.onpointerleave = () => {
  hideTooltip();
  if (hoveredGalaxy === null && hoveredStar === null) return;
  hoveredGalaxy = hoveredStar = null;
  draw();
};
canvas.onpointercancel = (event) => finishPointer(event, false);
canvas.onlostpointercapture = (event) => finishPointer(event, false);
const workspaceFileGraph = buildWorkspaceFileGraph();
setExplorer(!compact.matches);
byId("workspace-stats", "span").textContent =
  nodes.length + " クレート  ·  " + workspaceFileGraph.marks.length + " Rust ファイル";
byId("index-state", "span").textContent = insights ? "SCIP 索引あり" : "SCIP 索引なし";
new ResizeObserver(draw).observe(canvas);
updateOptions();
const impact = nodes.map((_, index) => traverse(index, "impact", activeEdges()).queue.length - 1);
const greatestImpact = impact.indexOf(Math.max(...impact));
elements.mode.value = "impact";
if (!workspaceFileGraph.changed.size) {
  required(elements["structure-view"].querySelector("option[value=changes]"), "galaxy view").textContent = "銀河（全体）";
  changeCrateLabel.firstChild!.textContent = "クレート";
}
if (workspaceFileGraph.changed.size || workspaceFileGraph.marks.length) elements["structure-view"].value = "changes";
choose(greatestImpact < 0 ? null : greatestImpact);
renderGraphMode();
renderTestPlan();
pionInsights();
pionWorkbench();
fitChangeView();
introduceGalaxies();
