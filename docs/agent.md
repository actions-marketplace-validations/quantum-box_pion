# Review with a local agent

There are two independent workflows. Use `insights` to attach names and
reasons to groups of functions. Use `improve` to evaluate a proposed edit
against a measured baseline. Both work with a program you choose.
Pion has no built-in model endpoint. A program can use a local model,
a remote service you approve, or a deterministic script.

Treat executable programs, dependencies, build scripts and proposed code
as trusted inputs. An isolated copy protects the original files from the
edit operation. It does not restrict the operating system access of the
agent, Cargo or the code being tested. Use a separate sandbox for
untrusted code. Check the data before sharing any packet or report.

## Suggest responsibilities

```sh
cargo pion index
cargo pion insights --scip target/pion/index.scip --format agent \
  --focus src > target/pion/request.json
```

The packet contains `task`, `response` (the expected shape), `revision`,
`functions` with source sites and metrics, directed `references_from_to`,
shared `resources`, `file_connections`, `observed_links`, `groups`,
`domain_links`, `invariants`, `candidates` and the latest `changes`.
`similarity.pairs` contains [neighbor scores](quality.md#compare-functions)
only when both function IDs are in scope. It omits raw vectors and
shared example IDs. The overview is bounded, so missing pairs are
inconclusive.
The repeatable `--focus` restricts proposed members to functions below
the given paths. Cross-file evidence, decisions, invariants and changes may
mention other paths. Normal packets omit function source. Adding
`--include-code` requires an explicit focus and includes the matched
function text, from its signature through its closing brace.

A program reads one JSON object from standard input and writes a single
JSON object to standard output. Use standard error for diagnostics. Copy
`revision` from the request, use only function IDs from `functions`,
supply a short unique ID, a label, a reason and at least one member per
group. Return an empty `groups` array for insufficient evidence.

```json
{
  "revision": "<copy from the request>",
  "groups": [{
    "id": "credit-limit",
    "label": "Enforce the account credit limit",
    "reason": "Both routines compare the same limit before accepting a charge. Verify the shared policy with the owner.",
    "members": [12, 21]
  }]
}
```

Substitute actual IDs from the packet. The digest binds these IDs to the
ordered graph, source identities and resolved resources. It is independent
of optional history and trace samples. Rebuild the request after edits.

```sh
cargo pion insights --scip target/pion/index.scip --format agent --focus src \
  --agent /absolute/path/to/reviewer > target/pion/groups.json
cargo pion space --scip target/pion/index.scip --suggestions target/pion/groups.json
```

Pion validates the program's reply before printing it. You may also
prepare the response yourself and give it to `--suggestions`.
The [integration tests](../tests/design.rs) exercise the protocol with a
small local program. A response that references a stale graph, an unknown
member or duplicate IDs fails validation.

## Keep a decision

Open **設計レビュー → 責務と規則**. Check the proposed members, edit the label
and rationale, then choose **確認して記録** or **却下を記録**. Use
**保存する TOML を確認** to inspect the combined file, **判断を取り消す** to
remove the current decision, and **判断を TOML で保存** before closing the page. A static report keeps
unsaved edits in memory only. Pass the resulting file to the next review.
Commit it to share the decisions.

```toml
[[groups]]
id = "model:credit-limit"
label = "Account credit limits"
reason = "The ledger owns both adjustments and rejection of excess charges."
members = [
  { path = "src/ledger" },
  { path = "src/pay.rs", symbol = "shop::pay::reserve()" }
]

[[groups]]
id = "model:generic-validation"
label = "Generic validation"
reason = "This name conflates address validation and credit limits."
reject = true
```

Use workspace paths and the exact qualified symbol from the graph.
A directory covers its descendant files. A specific symbol must resolve
uniquely. Missing or ambiguous selectors remain visible as unresolved.
A matching ID supersedes the suggestion. Machine proposals use the
`model:` prefix in the review. A rejection has no members. A reviewed
group can be created directly in TOML. See the
[Pion example](review/pion-responsibilities.example.toml).

```sh
cargo pion space --scip target/pion/index.scip --responsibilities responsibilities.toml
```

Only confirmed groups produce responsibility-to-responsibility links.
Each link has a concrete caller and callee in the static graph. Overlap
alone cannot establish a link. Suggestions and decisions never remove
tests from a verification plan.

## Try an edit

```sh
mkdir -p target/pion
cargo pion improve --focus src/ledger.rs --goal complexity > target/pion/request.json
```

This preview builds a fresh index in a temporary copy. The request includes
the **complete text of each focused file**, including tests and comments.
The editable ranges in `functions[].body_range` are half-open UTF-8 byte
ranges inside production function bodies. Review `sources` and `before`.
Store any packet containing source in a private, Git-ignored location.

| Goal | Value that must strictly decrease within the selected files |
| --- | --- |
| `complexity` | Sum of branch complexity above one per production function |
| `coupling` | Sum of distinct directly referenced file counts per file |
| `cohesion` | Sum of extra internal components beyond the first in each file |
| `duplication` | Extra copies of identical substantial function bodies |

A program returns literal replacements against the original file on each
attempt. Each `before` fragment must be unique, nonblank and inside an
editable body. Edits must be disjoint. The following example assumes a
function returning `bool`.

```json
{
  "revision": "<copy from the request>",
  "reason": "Return the comparison directly to remove a redundant branch.",
  "edits": [{
    "path": "src/ledger.rs",
    "before": "if amount <= limit { true } else { false }",
    "after": "amount <= limit"
  }]
}
```

```sh
cargo pion improve --focus src/ledger.rs --goal complexity --rounds 3 \
  --execute --agent /absolute/path/to/refactorer --output target/pion/ledger.diff
git apply --check target/pion/ledger.diff
```

Supply the relevant `--policy`, `--checks`, `--scenarios`,
`--responsibilities` and `--runner` explicitly. Paths for review inputs
are workspace-relative. Use `--include-untracked` to include new files.
Dependencies must be available offline. `--timeout` bounds individual
tool invocations. The program receives up to `--rounds` requests (1–10).
Each rejection appends the reason to `feedback` for the next attempt.

1. Pion saves a baseline in a disposable checkout and requires a successful
   full audit with observed tests.
2. Each proposal starts in a new copy. Pion checks the revision, paths,
   literal edits, body boundaries and Rust syntax. It runs focused tests
   against the baseline index before paying for a new index.
3. A fresh review must pass [the regression checks](quality.md#compare-revisions),
   preserve the matched function inventory and reduce the chosen measure.
4. Pion executes the [selected jobs and full audit](verify.md), checks that
   the same test names were observed and verifies the patch stayed unchanged.
5. On success a new patch file and a JSON result are produced. Pion refuses
   to overwrite an existing file. Exhausting the attempts returns 2 with
   reasons and leaves no patch. Pion never applies the patch for you.

A decrease in one measure and passing tests cannot establish equivalence.
Review the patch and add relevant property checks before accepting it.
The [offline example](../tests/improve.rs) exercises rejection, retry and
acceptance with a deterministic program.
