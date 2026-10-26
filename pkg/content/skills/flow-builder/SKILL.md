# Flow Builder

Use this skill when designing or editing a Sluice Flow graph, ScriptNode, AgentNode, OrderNode, workspace mapping, trigger, or node dataflow.

## Two data lanes

Keep the Flow blackboard and the execution workspace distinct:

- The **blackboard** is a Flow-owned `BTreeMap<String, JSON value>`. A node's `inputs` bindings select blackboard keys and expose them under owner-visible names. A node's `outputs` bindings map owner-visible output names back to blackboard keys.
- The **execution workspace** is one shared mutable directory, `{data_root}/executions/{execution_id}`. Script and Order owners can read and write it; Flow snapshots and recovery manage it. It is filesystem state, not a blackboard namespace.

Do not invent a generated key, a per-node workspace, or a file-reference type. Large values and files remain ordinary JSON values and ordinary relative paths.

## Bindings and node values

Bindings are explicit pairs:

```json
{ "name": "price", "key": "market.price" }
```

The owner sees `price`; `market.price` remains the blackboard key. Missing input keys fail binding. On successful owner completion, only names declared by output bindings are patched to their configured blackboard keys. Running, failed, cancelled, or interrupted work does not publish a successful output patch.

For a ScriptNode, the resolved input object is available as `globalThis.__sluice_inputs`. It preserves JSON types and uses the binding names, not the source blackboard keys:

```js
const price = __sluice_inputs.price; // scalar
const quote = __sluice_inputs.quote; // object, for example { bid: 99, ask: 101 }
```

Assign owner-visible output names to `globalThis.__sluice_outputs`. The configured bindings decide which values become blackboard values:

```js
__sluice_outputs.isTradable = __sluice_inputs.price < 100;
__sluice_outputs.metrics = { spread: __sluice_inputs.quote.ask - __sluice_inputs.quote.bid };
```

`__sluice_outputs` is the existing Script completion surface. It does not create a second output protocol or an output tool. The Flow inspector presents successfully committed bound outputs in the node's existing owner output view.

## Logs, errors, and published values

Logging is observation, not publication:

```js
console.log("checking", __sluice_inputs.price);
```

This is captured in the Script console logs and does not add a blackboard value. Publish data by assigning a named value to `__sluice_outputs`.

Script errors are failures. A failing RPC also throws; handle it if the script can recover:

```js
try {
  const flows = await sluice.rpc("flow.listFlows", {});
  __sluice_outputs.flowCount = flows.flows.length;
} catch (error) {
  console.error("Flow lookup failed", error);
  throw error; // leave the node failed rather than publishing a made-up result
}
```

The result returned by `sluice.rpc(operation, input)` is an ordinary JSON value and may be retained in a named output, as above. RPC errors and malformed/unsupported inputs stay on the existing typed error path; do not invent fallback output contracts.

## Sluice RPC

Use the normal generated operation surface from a ScriptNode:

```js
const result = await sluice.rpc("flow.listFlows", {});
```

The operation string is the generated descriptor's qualified operation (domain plus operation name), and the second argument must match that operation's generated input shape. Discover operation names and input shapes from the generated normal operation descriptors and RPC schema/client output for the current build. Do not guess names or pass a broad untyped object.

Privileged operations are structurally unavailable, not merely rejected by a convention. The Script guest receives only generated normal operation descriptors; privileged request variants are omitted from that catalog. A script cannot call runtime controls such as Flow runtime start/stop or retention update through `sluice.rpc`.

## Shared workspace and artifacts

The Script guest has one WASI preopen: the execution root is guest `/`. The execution root is shared by all nodes in that run. Read and write relative paths deliberately:

An authored Script may write the conventional node directory, for example
`artifacts/<node-id>/summary.json`, using the guest's existing filesystem facilities.

Each executable leaf has the convention `artifacts/<node-id>/` beneath that shared root. Flow creates it before owner dispatch. The `<node-id>` is the existing stable Flow node ID. The convention is not injected through `__sluice_inputs`, a lifecycle field, a Script global, or Agent metadata. A Script may publish the relative path as an ordinary JSON string when useful:

```js
const artifactPath = "artifacts/price-check/summary.json";
__sluice_outputs.artifactPath = artifactPath;
```

That string is not a typed file reference and does not guarantee that another owner can read it. Inspection attributes files only from that node's own conventional directory; arbitrary shared-root files are not assigned to a node.

Agent filesystem behavior is intentionally unchanged. Agent tasks use the common execution root as their session CWD, but this feature does not change the Agent CWD or filesystem root and does not guarantee Agent access to Flow artifact directories. Do not describe `artifacts/<node-id>/` as an Agent capability.

## Knowledge mappings and writeback

Flow workspace mappings use a known Knowledge directory as a source, copy its files into a destination relative to the execution root, and materialize those inputs before owner dispatch. A mapping has `directory`, optional `destination` (empty means the root), and one of:

- `ReadWriteDelete`: terminal writeback may update/delete the mapped source;
- `ReadWrite`: terminal writeback may update the mapped source without deletion;
- `ReadOnly`: no source writeback.

Writeback occurs after a natural terminal run. Abort does not write mapped changes back. Editor saves are independent of run writeback. Preserve the configured destination and policy; do not treat a mapping as a blackboard binding or promise that every workspace file is a node output.

## Invocation and `workflow/trigger.json`

Every prepared execution writes `workflow/trigger.json` in the shared execution root. Its current JSON shape is:

```json
{
  "kind": "Manual",
  "triggeredAt": "2026-09-13T12:00:00Z",
  "data": { "symbol": "BTC", "source": "button" }
}
```

`kind` is the invocation kind (`Manual`, `Schedule`, `Event`, or `Strategy`). The `data` value is the Flow start `pulse`: object pulses are retained as objects; scalar pulses are wrapped as `{ "value": ... }`. Use this file for invocation context when appropriate; it is workspace state, not an automatically bound input.

## Agent tasks

AgentNode inputs use the same named binding mechanism. With no bound inputs, the configured prompt is submitted unchanged. With nonempty inputs, Discuss appends a clearly delimited `Sluice task inputs` JSON block containing the node-visible names and resolved values to the configured prompt. JSON scalar, array, object, boolean, and null types remain ordinary JSON values. Agent Tick does not repeat the block.

This does not add Agent output parsing or an Agent output-submission tool. Terminal assistant content and existing Agent output projection remain authoritative; configured Agent output bindings use the existing owner lifecycle boundary.

## Current limits

- The workspace is shared and concurrent writes are possible; do not infer ownership from arbitrary files or before/after diffs.
- `artifacts/<node-id>/` is a convention, not a per-node sandbox, injected input, global, metadata field, or durable path-list contract.
- `sluice.rpc` is generated and typed at the boundary; it is not a filesystem API, and the guest does not receive privileged operations.
- `__sluice_inputs` is the Script input global.
- `__sluice_outputs`, console capture, RPC behavior, fuel/timeout limits, checkpoints, Iroh documents/blobs, clean recovery, and retention remain on their existing paths.
- A cancelled or aborted run skips Knowledge mapping writeback, and failed or nonterminal owners do not publish successful bound outputs.
- Do not promise Agent access to artifact directories, generated file-reference values, output tools, per-node workspaces, or output contracts that are not present in the current Flow/Tasks/Discuss APIs.
