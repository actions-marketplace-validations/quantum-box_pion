// One row type per tab. The same association is used for list rendering,
// cross-tab links and returning to a selection.
type FileRow = ReviewFile | { path: string; missing: true };
type TraceRow = (TraceLink & { node?: never }) | (Observation & { node: SymbolId });
interface SingleTest extends TestGroup {
  indexed: SymbolId[];
  observed: SymbolId[];
}
interface ReviewItems {
  files: FileRow;
  modules: DesignModule;
  similarity: SymbolId;
  resources: DataResource;
  connections: Connection;
  groups: Responsibility;
  cycles: Cycle;
  functions: SymbolId;
  pairs: FilePair;
  candidates: Candidate;
  singles: SingleTest;
  inputs: SourceInput;
  timeline: Period;
  rules: RuleFinding;
  mutations: MutationEdit;
  trace: TraceRow;
  checks: CheckJob;
}
type ViewName = keyof ReviewItems;
type ReviewViews = { [K in ViewName]: ReviewView<ReviewItems[K]> };
type DesignViews = Pick<ReviewViews, "modules" | "similarity" | "resources" | "connections" | "groups">;
type QualityViews = Omit<ReviewViews, "files" | "cycles" | "functions" | "pairs">;
interface ReviewView<T> {
  items: T[];
  options: readonly (readonly [string, string])[];
  note: string;
  paths(item: T): string[];
  row(item: T): [name: string, meta: string, status?: string, color?: string];
  detail(item: T): void;
  accept?(item: T, mode: string): boolean;
  search?(item: T): string;
  order?(items: T[], mode: string): T[];
  metric?(item: T, mode: string): number;
  placeholder?: string;
  empty?: string;
  unit?: string;
  count?: number;
  ignoreChanges?: boolean;
  setup?: false | [title: string, body: string, example: string];
}
type ReviewAction = {
  [K in ViewName]: [label: string, name: K, item: ReviewItems[K] | null | undefined, search?: string];
}[ViewName];
type SourceLocation = { path: string; line?: number | null };
interface EvidenceEdge {
  reference: Site;
  definition: SourceLocation;
  symbol: string;
}
type Figure = [label: string, value: string | number, color?: string];

interface ReviewUI {
  insights: Insights;
  detail: HTMLElement;
  element<T extends keyof HTMLElementTagNameMap>(
    tag: T,
    text?: string | number,
    className?: string
  ): HTMLElementTagNameMap[T];
  button(text: string, action: () => void, className?: string): HTMLButtonElement;
  link(text: string, action: () => void): HTMLButtonElement;
  follow<K extends ViewName>(name: K, item?: ReviewItems[K], search?: string): void;
  source(site: SourceLocation | null): HTMLElement;
  symbolLink(id: SymbolId): HTMLElement;
}
interface RelatedUI {
  fileByPath: Map<string, ReviewFile>;
  codeAt(site: Site | null, container?: HTMLElement): void;
  heading(text: string): void;
  related<T>(title: string, items: T[], render: (item: T) => Node, container?: HTMLElement): void;
  evidence(edge: EvidenceEdge, prefix?: string): HTMLElement;
}
interface QualityUI extends ReviewUI, RelatedUI {
  fileLink(path: string): HTMLElement;
  functionIds: Set<SymbolId>;
  hasApi(id: SymbolId): boolean;
}
interface SimilarityUI extends ReviewUI {
  where(id: SymbolId): string;
  fnName(id: SymbolId): string;
  title(text: string): void;
  line(text: string, color?: string): void;
  join(nodes: Node[], separator?: string): DocumentFragment;
}
interface DesignUI extends SimilarityUI, RelatedUI {
  file(path: string): HTMLElement;
  figures(entries: Figure[], container?: HTMLElement): void;
  actions(container: HTMLElement, entries: ReviewAction[]): void;
  warning: string;
  ok: string;
}
