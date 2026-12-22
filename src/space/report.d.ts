// Browser-facing fields of the four JSON records written by space::write.
// Symbol and file indices are local to this snapshot. Sites use one-based lines.
interface SpacePayloads {
  workspace: WorkspaceData;
  "source-snapshot": SourceSnapshot;
  /** Highlighted runs per file, as `<letter><gap>,<length>` in base 36 UTF-16 units. */
  "source-highlights": SourceSnapshot;
  "pion-references": ReferenceData;
  "pion-test-plan": PlanReview | null;
}

type Position3D = [number, number, number];
type CrateKind = "normal" | "dev" | "build";
type CrateEdge = [from: number, to: number, kinds: CrateKind[]];
type DependencyDelta = [source: string, target: string, count: number];
interface WorkspaceData {
  nodes: { name: string; path: string; group: string; position: Position3D }[];
  edges: CrateEdge[];
  changed_rust_paths: string[];
  dependency_changes: { added: DependencyDelta[]; removed: DependencyDelta[] } | null;
  insights: Insights | null;
  repository_prefix: string;
}

type FileEntry = [crate: number, path: string];
type SourceSnapshot = Record<number, Record<string, string>>;
interface ReferenceData {
  files: FileEntry[];
  definitions: Record<number, Record<number, [file: number, line: number][]>>;
  file_dependencies: Record<number, Record<number, number>>;
  indexed_files: number[];
}
interface PlanReview {
  crates: {
    package: string;
    all: boolean;
    tests: string[];
    integration?: string[];
    test_paths: Partial<Record<string, string[]>>;
    reasons: string[];
    features: string[];
  }[];
  scenarios: { path: string; reasons: string[] }[];
  scenario_diagnostics: { issue: string; scenarios: string[] }[];
  checks: { id: string; selected: boolean; invariant: string | null; inputs: CheckInput[]; reasons: string[] }[];
  uncovered: string[];
  documentation?: string[];
  scopes?: Record<string, Record<string, {
    kind: "import" | "module" | "impl";
    definitions: string[];
  }>>;
  trace?: {
    baseline_tests: number;
    matched_probes: number;
    excluded_probes: number;
    stale_files: string[];
  };
  whole_crates: number;
  narrowed_tests: number;
  traced_in_whole_crates: number;
}

type SymbolId = number;
interface Site {
  path: string;
  line: number;
}
interface ReviewSymbol {
  name: string;
  site: Site | null;
  dependents: SymbolId[];
  test?: string;
  scenario?: string;
  scenarios?: string[];
  next_test?: SymbolId;
  next_scenario?: SymbolId;
}
interface ReferenceEdge {
  reference: Site;
  definition: Site;
  symbol: string;
}
interface ReviewFile {
  path: string;
  incoming: number;
  dependencies: ReferenceEdge[];
  changes?: number;
}
interface Cycle {
  files: string[];
  example: ReferenceEdge[];
}
interface FilePair {
  left: string;
  right: string;
  shared: number;
  left_changes: number;
  right_changes: number;
  percent: number;
  direct_reference: boolean;
  examples: string[];
}
interface Insights {
  files: ReviewFile[];
  cycles: Cycle[];
  symbols: ReviewSymbol[];
  functions: SymbolId[];
  tests: number;
  scenarios: number;
  untraced_scenarios: number;
  scenario_diagnostics: {
    reason:
      | "no_handler"
      | "graphql_field_not_found"
      | "unreadable_request"
      | "unreadable_file"
      | "no_requests"
      | "no_reference_graph";
    method?: string;
    path?: string;
    field?: string;
    scenarios: string[];
  }[];
  ambiguous_symbols: { name: string; sites: Site[] }[];
  history: { inspected: number; excluded: number; max_files: number; min_shared: number; pairs: FilePair[] } | null;
  quality: Quality;
}

interface SourceInput {
  site: Site;
  kind: "include" | "sql" | "binary" | "file" | "file_write" | "build" | "environment";
  target: string | null;
  name: string;
  owner_line: number | null;
}
interface CheckInput {
  kind: "implementation" | "specification" | "model" | "build";
  path: string;
  symbol?: string;
}
interface CheckJob {
  id: string;
  invariant: string | null;
  inputs: (CheckInput & { available: boolean; functions: SymbolId[] })[];
  result: { revision: string; outcome: "passed" | "failed" | "inconclusive" | "skipped" } | null;
}
interface RuleFinding {
  id: string;
  from: string;
  deny: string;
  indirect: boolean;
  except: string[];
  sources: number;
  targets: number;
  violations: number;
  examples: {
    reference: Site;
    target: string;
    line: number | null;
    kind: "symbol" | SourceInput["kind"];
    symbol: string;
  }[][];
}
interface MutationEdit extends Site {
  column: number;
  original: string;
  replacement: string;
  outcome: "listed" | "killed" | "survived" | "build_error" | "timeout" | "inconclusive";
  failed_tests: string[];
  elapsed_ms: number;
  current: boolean;
  function: SymbolId | null;
}
interface Signal {
  kind: "branches" | "dependents" | "file_changes" | "cycle_reference" | "no_check" | "one_test" | "survived";
  count?: number;
}
interface Candidate {
  function: SymbolId;
  reasons: Signal[];
}
interface TestGroup {
  test: SymbolId;
  functions: SymbolId[];
}
interface Observation {
  hits: number;
  tests: SymbolId[];
}
interface TraceLink extends Observation {
  caller: SymbolId;
  callee: SymbolId;
  static_reference: boolean;
  via_command: boolean;
}
interface TraceReport {
  baseline_tests: number;
  elapsed_ms: number;
  skipped_routines: number;
  skipped_files: string[];
  unmatched: string[];
  stale: string[];
  excluded_probes: number;
  nodes: Record<SymbolId, Observation>;
  links: TraceLink[];
}
interface Quality {
  design: Design;
  similarity: Similarity;
  test_targets: Record<string, string>;
  inputs: SourceInput[];
  missing_sources: string[];
  functions: Record<
    SymbolId,
    {
      complexity: number | null;
      end: number | null;
      test_code: boolean;
      test_witnesses: SymbolId[];
    }
  >;
  single_tests: TestGroup[];
  observed_single_tests: TestGroup[];
  rules: RuleFinding[];
  mutations: { baseline_tests: number | null; mutations: MutationEdit[] } | null;
  candidates: Candidate[];
  checks: CheckJob[];
  trace: TraceReport | null;
  timeline: Period[];
  /** Absent in reports written before the quality view. */
  findings?: Findings;
}
type FindingKind = "changed_and_complex" | "unguarded" | "cascading" | "scattered";
interface Findings {
  files: number;
  tests: number;
  history: boolean;
  thresholds: { complexity: number; changes: number; impact: number; incoming: number };
  items: { kind: FindingKind; path: string; score: number }[];
}

interface DesignModule {
  path: string;
  package: string;
  components: SymbolId[][];
  roles: string[];
  cohesion_percent: number | null;
  structural_similarity_percent: number | null;
  vector_functions: number;
  outgoing: number;
  incoming: number;
  impact: number;
  truncated: boolean;
  exposed: number;
  foreign_fields: number;
  complexity: number;
  untested: number;
}
interface ResourceAccess {
  function: SymbolId;
  line: number;
  mode: "read" | "write" | "update" | "borrow_mut" | "receiver";
}
interface DataResource {
  name: string;
  kind: "field" | "file" | "environment" | "unresolved";
  field?: SymbolId | null;
  target?: string | null;
  uses: ResourceAccess[];
}
interface Connection {
  left: string;
  right: string;
  left_uses_right: boolean;
  right_uses_left: boolean;
  observed_calls: number;
  command_calls: number;
  shared_resources: number[];
  history_pair: number | null;
}
interface Decision {
  id: string;
  label: string;
  reason: string;
  reject: boolean;
  members: { path: string; symbol: string | null }[];
}
interface Responsibility {
  id: string;
  label: string;
  reason: string;
  origin: "reviewed" | "model" | "name" | "body" | "data";
  members: SymbolId[];
  unresolved: string[];
  rejected: boolean;
  decision?: Decision;
}
interface Design {
  profiles: Record<SymbolId, { size: number; visibility: string; complexity: number; tests: number }>;
  modules: DesignModule[];
  resources: DataResource[];
  unresolved: (ResourceAccess & { member: string })[];
  large_resources: number;
  groups: Responsibility[];
  connections: Connection[];
  packages: { name: string; dependencies: string[]; affected: string[] }[];
  domain_links: { from: string; to: string; references: number; caller: SymbolId; callee: SymbolId }[];
}

type Axis = "structure" | "data" | "tests" | "specification" | "history" | "meaning";
interface SharedFeature {
  kind: "reference" | "caller" | "resource" | "test" | "check";
  id: number;
}
interface SimilarityPair {
  left: SymbolId;
  right: SymbolId;
  direct: boolean;
  scores: Record<Axis, number | null>;
  shared_counts: Record<Axis, number | null>;
  shared: SharedFeature[];
  history_pair: number | null;
}
interface Similarity {
  pairs: SimilarityPair[];
  test_limit: number;
  test_overflow: number;
  neighbors_per_axis: number;
  common_features: number;
  embeddings: { model: string | null; dimensions: number; restricted: boolean };
}

type MetricTotals = {
  functions: number;
  disconnected: number;
  shared_bodies: number;
  public_functions: number;
  mixed_roles: number;
  implicit_pairs: number;
  untested: number;
  violations: number;
  survivors: number;
  unmatched: number;
};
interface MetricChange {
  subject: string;
  site?: Site;
  metric: string;
  direction: "regression" | "review" | "improvement";
  before: number;
  after: number;
  action: string;
}
interface HistoricalFunction extends Site {
  name: string;
}
interface Period {
  label: string;
  files: number;
  edges: number;
  cycles: number;
  tests: number;
  functions: number;
  with_test: number;
  quality: MetricTotals | null;
  delta: {
    comparable: boolean;
    compared: number;
    profiles_compared: number;
    unmatched_before: number;
    unmatched_after: number;
    changes: MetricChange[];
    moved: { from: HistoricalFunction; to: HistoricalFunction }[];
    lost_tests: HistoricalFunction[];
    gained_tests: HistoricalFunction[];
    added_files: string[];
    removed_files: string[];
    added_edges: [string, string][];
    removed_edges: [string, string][];
    added_cycles: string[][];
    removed_cycles: string[][];
  } | null;
}
