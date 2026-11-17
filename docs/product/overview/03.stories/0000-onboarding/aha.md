---
title: "0000 Onboarding: 02 - Aha"
description: Proposed Shape, Connect, and Recall journeys that demonstrate new value, earn Bills, and progressively open Yach's project views.
---

**It does something my existing tools can't.** Fifteen minutes is the product goal, not a measured result. Every Aha earns one of three skills asked of Sonya:

| Skill | What the user asks for | Bill | Unlocks |
|---|---|---|---|
| Shape | Change how tickets run: checks, meaningful gates, publish flows, upstream's rules | 02s · rubber duck | Context |
| Connect | Bring in a machine, a pusher or a person | 02c · localhost | Terrain |
| Recall | Go back to versions, what ran and the evidence | 02r · rebase | River |

The first skill also opens **Now**. The other two follow through Sonya, each with its own Bill 02; all three open the whole project screen and make the Workshop appear.

{{< gallery(src="02.aha/the-other-two-skills.png", width=1717, height=916, title="After a first Aha (here Shape), the user asks Sonya for Connect and Recall, earning Bills 02c and 02r and opening Terrain and River") >}}

Each Aha makes one thing safer: a privilege people over-grant their harness becomes a pusher or a Yach capability. Copy says "your harness no longer needs …", never "can't"; what a session can reach still depends on the harness and the user's isolation.

## Collaborate across stacks

**Skill:** Connect (Bill 02c · localhost · unlocks Terrain). **Suits:** [open-source contributor](../../02.personas/open-source-contributor.md).

They invite another contributor into selected work for feedback, without assuming maintainers use Yach, then prepare a conventional patch or pull request through the project's existing process.

**Moment:** "We could work together in our own space, and upstream gets a normal contribution."

**Trust to earn:** respect project permissions and licensing, let the contributor review what leaves their environment, and never make upstream join a collective or receive an opaque artifact.

## Review together

**Skill:** Connect (Bill 02c · localhost · unlocks Terrain). **Suits:** [conversational builder](../../02.personas/conversational-builder.md).

They try an idea in a Just do it ticket and steer the agent through conversation, then invite a collaborator to see the relevant work and context, selecting what to share. Feedback comes back through the chosen workflow; nothing unrelated is shared and nothing is published automatically.

**Moment:** "They got the idea and the work, not just a screenshot and a giant chat transcript."

**Trust to earn:** show what the other person can see and do, without requiring the user to understand keys.

## Release from your machine

**Skill:** Connect (Bill 02c · localhost · unlocks Terrain). **Suits:** [maintainer](../../02.personas/maintainer.md).

{{< gallery(src="02.aha/connect-release-from-my-machine.png", width=1717, height=916, title="Storyboard: release from my own machine, verifiably") >}}

They pair their build box and choose a crates.io pusher there. A release runs on their own machine only after approval, and anyone can verify what was built and who approved it.

**Your harness no longer needs:** the registry token. It lives with the pusher on the build box, never in the session's environment.

## Review and return fixes

**Skill:** Connect (Bill 02c · localhost · unlocks Terrain). **Suits:** [small team](../../02.personas/small-team.md).

{{< gallery(src="02.aha/connect-reviewed-in-two-minutes.png", width=1755, height=896, title="Storyboard: reviewed in two minutes, and the fix came back by itself") >}}

One developer brings an existing issue and a familiar check into a ticket, connects one teammate (known by their key, outside the user's circle) and selects the work to share. A Yach pusher shares the ticket's story, encrypted for the teammate's approved machines. The teammate gets intent, change and evidence together and returns a finding that guides another work and check iteration. The rest of the team need not migrate.

**Moment:** "The review arrived with the story attached, and the feedback went back to the work."

**Your harness no longer needs:** broad repo or org access, or pasted context, to get a review.

**Trust to earn:** make the recipient's access and authority visible; distinguish an unverified fix from a completed one. The sharing interface is a first design.

## Remote build, local decision

**Skill:** Connect (Bill 02c · localhost · unlocks Terrain). **Suits:** [maintainer](../../02.personas/maintainer.md).

They bring an existing build command into a project, authorize a suitable build machine and run a ticket's build flow, choosing build-and-observe or build-then-approve. From another machine they see what ran, where, and whether it passed; if they chose an approval, they respond through an appropriate surface.

**Moment:** "My build box did the work; I can see what happened and whether it needs me."

**Trust to earn:** show command scope, evidence, machine availability and the real decision state. Tyto's approval node supports Slack and Telegram; a native decision surface is not built.

## Take work with you

**Skill:** Connect (Bill 02c · localhost · unlocks Terrain). **Suits:** [solo builder](../../02.personas/solo-builder.md).

They work on a small real change with an interactive agent, authorize their laptop or remote coding machine, then open the ticket there and keep going, without silently overwriting local changes.

**Moment:** "I didn't just send myself a chat link. I brought the work with me."

**Trust to earn:** the authorization says which machine is connected and what it may access; if work isn't yet available there, the product says so and local work stays useful.

## Recover what worked

**Skill:** Recall (Bill 02r · rebase · unlocks River). **Suits:** [conversational builder](../../02.personas/conversational-builder.md).

{{< gallery(src="02.aha/recall-never-lose-what-worked.png", width=1670, height=941, title="Storyboard: never lose the version that worked") >}}

They make something with an agent and steer it several times. Every steer is a version Yach keeps; a bad turn is undone by restoring the version that worked, in one click.

**Your harness no longer needs:** destructive git or delete permissions (`reset --hard`, force-push, `rm`).

## Approve once and ship

**Skill:** Shape (Bill 02s · rubber duck · unlocks Context). **Suits:** [solo builder](../../02.personas/solo-builder.md).

{{< gallery(src="02.aha/shape-approve-once.png", width=1448, height=1086, title="Storyboard: approve once, and it ships") >}}

They do real work in their familiar harness on the ticket they started from Yach. Sonya proposes a new default graph, build → approve → publish, beside the old just-do-it → approve. The gate's policy is *checks pass plus your approval*, so Approve is a real decision; then the GitHub pusher opens and merges the PR. Tickets land on main one after another, each with its checks and publish.

**Your harness no longer needs:** GitHub write access. Nothing leaves until they approve.

## Pass project checks

**Skill:** Shape (Bill 02s · rubber duck · unlocks Context). **Suits:** [open-source contributor](../../02.personas/open-source-contributor.md).

{{< gallery(src="02.aha/shape-passed-their-checks.png", width=1774, height=887, title="Storyboard: it passed their checks on the first try") >}}

They start a ticket from an upstream issue. Upstream's own CONTRIBUTING and agent instructions shape how the ticket runs, and takeoff prepares an environment from them that just builds, even in an unfamiliar repo. They work with an agent in their normal environment, run the relevant check, review against the issue and prepare a normal pull request.

**Your harness no longer needs:** GitHub access for the build. It comes only to a later interactive pass that fixes or shepherds the PR, through pusher-backed tools.

## Inspect and decide

**Skill:** Shape (Bill 02s · rubber duck · unlocks Context). **Suits:** [maintainer](../../02.personas/maintainer.md).

They bring their familiar check into a ticket as a build flow, run it and see what happened. The gate after it opens on the reviewers they configured: a passing check alone never opens it, and the gate waits for their approval when that is the policy. Watching a result never requires approving it.
