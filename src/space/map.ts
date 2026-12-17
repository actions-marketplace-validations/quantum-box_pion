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
}

let selected: number | null = null;
let matches = new Set<number>();
let points: IndexedPoint[] = [];
let visiblePoints: (HitPoint & { index: number })[] = [];
let visibleFilePoints: (HitPoint & { file: ChangeMark; isChanged?: boolean })[] = [];
let visibleDirectories: (HitPoint & { entry: DirectoryMark })[] = [];
let visibleReviewEdges: ReviewEdge[] = [];
let visibleEdges: (CrateEdge | LocalEdge)[] = [];
let codeGraph: CodeGraph | null = null;
const camera = { yaw: 15, pitch: 22, zoom: 110, panX: 0, panY: 0 };
let localZoom = 100;
const semanticReferences = payload("pion-references");
const semanticFiles = semanticReferences.files ?? [];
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
const changeFile = byId("change-file", "select");
const changeFileLabel = byId("change-file-label", "label");
const changeEdge = byId("change-edge", "select");
const changeEdgeLabel = byId("change-edge-label", "label");
changeFile.onchange = changeEdge.onchange = draw;
function currentChangeScope() {
  const single = changeFile.value !== "";
  const onlyDeltas = changeEdge.value === "delta";
  if (!single && !onlyDeltas) return workspaceFileGraph;
  const id = Number(changeFile.value);
  const { changeMarks } = workspaceFileGraph;
  const changed = single ? new Set([id]) : workspaceFileGraph.changed;
  const changeConnections = workspaceFileGraph.changeConnections.filter(
    ([from, to, kind]) => (!single || from === id || to === id) && (!onlyDeltas || kind)
  );
  const affected = new Set([...changed, ...changeConnections.flatMap(([from, to]) => [from, to])]);
  const affectedCrates = new Set([...affected].map((file) => changeMarks[file].crate));
  return { changeMarks, changed, affected, affectedCrates, changeConnections };
}
function drawChangedFiles(project: Project, scope: ReturnType<typeof currentChangeScope>) {
  const { changeMarks: marks, changed, affected, changeConnections } = scope;
  const positions = new Map([...affected].map((id) => [id, project(...marks[id].position)]));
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
    ctx.globalAlpha = kind ? 0.95 : dependency_changes ? 0.33 : 0.6;
    ctx.strokeStyle = color;
    ctx.beginPath();
    ctx.moveTo(a.x, a.y);
    ctx.lineTo(b.x, b.y);
    ctx.stroke();
    drawDependencyArrow(a, b, color, markerRadius(b, changed.has(to) ? 5 : 3) + 3);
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
  // Name every changed file. Neighbours get names only while they stay few.
  const named = ordered.filter(([id]) => changed.has(id) || affected.size <= 12).reverse();
  ctx.lineWidth = 3;
  ctx.lineJoin = "round";
  ctx.strokeStyle = "#07111f";
  for (const [id, point] of named) {
    const isChanged = changed.has(id);
    ctx.globalAlpha = isChanged ? 1 : 0.75;
    ctx.font = (isChanged ? "600 " : "") + "12px system-ui";
    ctx.fillStyle = marks[id].removed ? "#ff8194" : isChanged ? "#ffe2bd" : "#b9cde6";
    const x = point.x + markerRadius(point, isChanged ? 5 : 3) + 5;
    ctx.strokeText(marks[id].path, x, point.y + 4);
    ctx.fillText(marks[id].path, x, point.y + 4);
  }
}
// Frame the changed files. Their neighbours may fall outside the canvas.
function fitChangeView() {
  if (elements["structure-view"].value !== "changes" || !workspaceFileGraph.changed.size) return;
  camera.panX = camera.panY = 0;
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
      // The controls cover the top right. Leave room on the right for the names.
      camera.panX = canvas.clientWidth * 0.35 - (left + right) / 2;
      camera.panY = canvas.clientHeight * 0.62 - (top + bottom) / 2;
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
  codeGraph = null;
  renderGraphMode();
  jumpToReference(item);
}
function jumpToReference(item: SourceTarget) {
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
  const filePoint = !codeGraph && !node ? filePointAt(x, y) : null;
  const file = filePoint?.file;
  const directory =
    !codeGraph &&
    !node &&
    !file &&
    visibleDirectories.find((point) => Math.hypot(point.x - x, point.y - y) <= point.radius + 3)?.entry;
  if (directory) {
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
      (file.owner.layer ? "\n" + file.owner.layer.name : "");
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
const crateFilters = byId("crate-filters", "div");
const browseDetails = byId("browse-details", "button");
const browseSource = byId("browse-source", "button");
const detailsPanel = byId("details-panel", "aside");
const browseTestPlan = byId("browse-test-plan", "button");
const testPlanPanel = byId("test-plan-panel", "aside");
const testPlan = payload("pion-test-plan");
const sceneFooter = required(document.querySelector<HTMLElement>(".scene-footer"), "map footer");
const pointers = new Map<number, Point>();
let gesture: Gesture | null = null;
let openPanel: Panel | null = null;
function setPanel(panel: Panel | null) {
  openPanel = panel;
  detailsPanel.hidden = panel !== "details";
  sourceUI["source-panel"].hidden = panel !== "source";
  testPlanPanel.hidden = panel !== "plan";
  browseDetails.setAttribute("aria-expanded", String(panel === "details"));
  browseSource.setAttribute("aria-expanded", String(panel === "source"));
  browseTestPlan.setAttribute("aria-expanded", String(panel === "plan"));
}
function renderGraphMode() {
  const viewingCode = codeGraph !== null;
  byId("browse-insights", "button").hidden = viewingCode;
  crateFilters.hidden = viewingCode;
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
  if (byId("insights", "dialog")?.open) return;
  if (event.key !== "Escape" || (!openPanel && !codeGraph)) return;
  event.preventDefault();
  if (codeGraph) closeCodeGraph();
  else {
    if (openPanel === "plan") browseTestPlan.focus();
    setPanel(null);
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
browseDetails.onclick = () => setPanel(openPanel === "details" ? null : "details");
browseSource.onclick = () => {
  if (openPanel === "source") {
    setPanel(null);
    return;
  }
  setPanel("source");
  sourceUI["source-title"].focus({ preventScroll: true });
};
browseTestPlan.onclick = () => {
  if (openPanel === "plan") {
    setPanel(null);
    return;
  }
  setPanel("plan");
  byId("test-plan-title", "h2").focus({ preventScroll: true });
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
  byId("test-plan-totals", "p").textContent =
    crates.length +
    " クレート（全件実行 " +
    whole_crates +
    "） · 個別選定 " +
    narrowed_tests +
    " テスト · APIシナリオ " +
    scenarios.length +
    " 件 · 選定対象外 " +
    uncovered.length +
    " ファイル" +
    (traced_in_whole_crates ? " · 全件実行のうち参照を辿れたテスト " + traced_in_whole_crates + " 件" : "");
  renderVerificationChecks(checks);
  const select = byId("test-plan-crate", "select");
  byId("test-plan-crate-label", "label").hidden = !crates.length;
  for (const [index, crate] of crates.entries()) {
    const mode = crate.all ? "全テスト" : crate.tests.length + " テスト";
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
  sourceUI["source-lines"].hidden = true;
  sourceUI["source-path"].textContent = "";
  byId("source-review-hint", "p").hidden = true;
  sourceUI["file-query"].value = "";
  sourceFiles = {};
  declarations = [];
  codeRelations.hidden = true;
  symbolQuery.value = "";
  symbolTarget.replaceChildren();
  symbolLinks.replaceChildren();
  if (index === null) return;
  sourceUI["source-title"].textContent = nodes[index].name + " のソースコード";
  const files = sourcePayload[index];
  if (!files) {
    sourceUI["source-status"].textContent = "収録されたRustファイルはありません。";
    return;
  }
  sourceFiles = files;
  indexDeclarations();
  filterDeclarations();
  codeRelations.hidden = false;
  sourceUI["source-status"].textContent = Object.keys(files).length + " Rustファイル";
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
  const path = sourceUI["source-file"].value;
  const viewer = sourceUI["source-lines"];
  const symbols = sourceUI["source-symbol"];
  symbols.replaceChildren(new Option("宣言を選択…", ""));
  viewer.replaceChildren();
  viewer.hidden = !path;
  codeOpen.disabled = !path;
  sourceDependencyButton.hidden = !path || currentFileId() === undefined;
  dependencyButton.hidden = codeGraph !== null || sourceDependencyButton.hidden;
  sourceUI["source-path"].textContent =
    path && sourceCrate != null
      ? nodes[sourceCrate].path.replace(/Cargo[.]toml$/, "") + path
      : "一致するファイルがありません。";
  const atLine = sourceFunctions.get(sourceUI["source-path"].textContent);
  byId("source-review-hint", "p").hidden = !atLine;
  if (!path) return;
  const fragment = document.createDocumentFragment();
  sourceFiles[path].split("\n").forEach((line, index) => {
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
    const code = document.createElement("code");
    code.textContent = line;
    row.append(gutter, code);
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
  visibleDirectories = [];
  visibleReviewEdges = [];
  visibleEdges = [];
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  const scale = (Math.min(width, height) * (codeGraph ? 0.28 * localZoom : 0.22 * camera.zoom)) / 100;
  const focalLength = codeGraph ? 3.8 : 6.8;
  const panX = codeGraph ? 0 : camera.panX;
  const panY = codeGraph ? 0 : camera.panY;
  const yaw = radians(camera.yaw);
  const pitch = radians(camera.pitch);
  const ratio = window.devicePixelRatio || 1;
  canvas.width = Math.round(width * ratio);
  canvas.height = Math.round(height * ratio);
  ctx.scale(ratio, ratio);
  const neighborhood = new Set(analysis ? analysis.queue : [selected]);
  for (const [from, to] of activeEdges()) {
    if (from === selected) neighborhood.add(to);
    if (to === selected) neighborhood.add(from);
  }
  function project(x: number, y: number, z: number) {
    const across = x * Math.cos(yaw) - z * Math.sin(yaw);
    const depth = x * Math.sin(yaw) + z * Math.cos(yaw);
    const vertical = y * Math.cos(pitch) - depth * Math.sin(pitch);
    const distance = y * Math.sin(pitch) + depth * Math.cos(pitch);
    const perspective = focalLength / (focalLength - distance);
    return {
      x: width / 2 + panX + across * scale * perspective,
      y: height / 2 + panY - vertical * scale * perspective,
      distance,
      perspective,
    };
  }
  if (codeGraph) {
    drawCodeGraph(codeGraph, project, width, height);
    return;
  }
  const { cratePositions } = workspaceFileGraph;
  const changeView = elements["structure-view"].value === "changes";
  const changeScope = changeView ? currentChangeScope() : null;
  changeFileLabel.hidden = !changeView || !workspaceFileGraph.changed.size;
  changeEdgeLabel.hidden = !changeView || !dependency_changes;
  mapHelp.hidden = changeView;
  changeSummary.hidden = !changeView;
  if (changeScope) {
    const { changed, affected, changeConnections } = changeScope;
    const missing = changed_rust_paths.length - workspaceFileGraph.changed.size;
    const added = changeConnections.filter((edge) => edge[2] === "added").length;
    const removed = changeConnections.filter((edge) => edge[2] === "removed").length;
    changeSummary.textContent =
      changed.size || affected.size
        ? "変更 " + changed.size + " ファイル · " + changeConnections.length + " 本"
        : "マップに表示できる変更Rustファイルがありません。";
    changeSummary.textContent += dependency_changes
      ? " ｜ 緑は追加 " + added + " 本、赤の破線は削除 " + removed + " 本、青は現在の周辺依存"
      : " ｜ 青は依存元、緑は依存先。増減の比較には --base-scip が必要です";
    if (missing) changeSummary.textContent += " ｜ スナップショットにない変更 " + missing + " 件";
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
    if (changeScope ? !changeScope.affectedCrates.has(index) : !matches.has(index) && !neighborhood.has(index))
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
elements.mode.onchange = () => {
  routeEnd = null;
  renderSelection();
};
elements.kind.onchange = renderSelection;
elements["structure-view"].onchange = () => {
  Object.assign(camera, { zoom: 110, panX: 0, panY: 0 });
  draw();
  fitChangeView();
};
elements.route.onchange = () => {
  routeEnd = elements.route.value === "" ? null : Number(elements.route.value);
  renderSelection();
};
elements.group.onchange = updateOptions;
elements.search.oninput = updateOptions;
elements.crate.onchange = () => choose(elements.crate.value === "" ? null : Number(elements.crate.value));
function orbit(horizontal: number, vertical: number) {
  const yaw = camera.yaw + horizontal;
  camera.yaw = ((((yaw + 180) % 360) + 360) % 360) - 180;
  camera.pitch = Math.max(-80, Math.min(80, camera.pitch + vertical));
}
function zoomBy(factor: number) {
  if (codeGraph) localZoom = Math.max(60, Math.min(220, localZoom * factor));
  else camera.zoom = Math.max(45, Math.min(700, camera.zoom * factor));
}
canvas.addEventListener(
  "wheel",
  (event) => {
    event.preventDefault();
    const units = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? canvas.clientHeight : 1;
    if (event.ctrlKey || event.metaKey) {
      zoomBy(Math.exp(-event.deltaY * units * 0.004));
    } else {
      orbit(event.deltaX * units * 0.35, -event.deltaY * units * 0.35);
    }
    draw();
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
  if (event.pointerType === "mouse" && event.button !== 0) return;
  hideTooltip();
  canvas.setPointerCapture(event.pointerId);
  pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
  if (!gesture) {
    const frame = pointerFrame();
    gesture = { start: frame, previous: frame, moved: false };
  } else {
    gesture.previous = pointerFrame();
    gesture.moved = true;
  }
};
canvas.onpointermove = (event) => {
  if (!gesture) {
    if (event.pointerType !== "touch") showTooltip(event);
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
  if (event.shiftKey && !codeGraph) {
    camera.panX += dx;
    camera.panY += dy;
  } else {
    orbit(dx * 0.55, dy * 0.38);
  }
  if (previous.distance > 5 && frame.distance > 5) zoomBy(frame.distance / previous.distance);
  gesture.previous = frame;
  draw();
};
function finishPointer(event: PointerEvent, selectPoint: boolean) {
  if (!pointers.delete(event.pointerId) || !gesture) return;
  if (pointers.size) {
    gesture.previous = pointerFrame();
    return;
  }
  if (gesture && !gesture.moved && selectPoint) {
    const rect = canvas.getBoundingClientRect();
    const x = event.clientX - rect.left;
    const y = event.clientY - rect.top;
    const nearby = visiblePoints.filter(
      (point) =>
        (codeGraph || matches.has(point.index)) &&
        Math.hypot(point.x - x, point.y - y) < (codeGraph ? Math.max(12, point.radius + 3) : point.radius + 3)
    );
    const file = !codeGraph && !nearby.length ? filePointAt(x, y)?.file : null;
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
canvas.onpointerleave = hideTooltip;
canvas.onpointercancel = (event) => finishPointer(event, false);
canvas.onlostpointercapture = (event) => finishPointer(event, false);
const workspaceFileGraph = buildWorkspaceFileGraph();
new ResizeObserver(draw).observe(canvas);
updateOptions();
const impact = nodes.map((_, index) => traverse(index, "impact", activeEdges()).queue.length - 1);
const greatestImpact = impact.indexOf(Math.max(...impact));
elements.mode.value = "impact";
// A review with edits starts on what changed rather than the whole workspace.
if (workspaceFileGraph.changed.size) elements["structure-view"].value = "changes";
choose(greatestImpact < 0 ? null : greatestImpact);
renderGraphMode();
renderTestPlan();
fitChangeView();
pionInsights();
