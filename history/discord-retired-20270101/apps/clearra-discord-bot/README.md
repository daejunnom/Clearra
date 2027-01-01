# Clearrabot

Clearrabot exposes the same search and utility families as the GUI. Oracle Gateway is the single Discord-facing runtime: it
owns slash commands, Modals, Message commands, `$`/`>` text commands, standalone
renders, acknowledgements, and result delivery. Heavy searches are proxied to
Tokyo `clearra-current-job`; that service never receives the Discord token,
interaction token, webhook URL, or channel credential.

## Active Discord surface

The public catalog has 33 executable commands in six groups. Each slash
subcommand and its corresponding `$` and `>` text forms use the same input,
worker and result contracts.

| Group | Subcommands |
| --- | --- |
| `pc` | solutions, path, minimals, score, score-minimals, tiling, failed-queue, score-finder |
| `build` | cover, probability, evaluate-cover-percent, evaluate-cover, evaluate-minimals, evaluate-score, evaluate-b2b-cover |
| `setup` | joint, build, pc, score |
| `forward` | spin, damage, build-100, ren |
| `spin-structure` | search, cover, guaranteed |
| `utility` | sequence, sequence-dependencies, parity, fumen, render, to-gray, mirror |

Use `/help` to list groups and `/help arguments:pc score` or `$help pc score` to
inspect named options. The settings commands, original GIF retrieval and help
are handled locally by Oracle. Legacy top-level search aliases, packed option
strings, compatibility namespaces and hidden text diagnostics are retired.
The [historical sources](../../docs/history/discord/README.md) are excluded
from the application package.

```text
/pc solutions next:P7P4 field:grid:__________ hold:empty kicktable:srs-plus
$pc solutions grid:__________ P7P4
>pc path --field grid:######____ --next I --lines 1
$pc score --field grid:######____ --next I --lines 1 --score-profile guideline
$build probability --base grid:__________ --target grid:####______ --next I --finesse inputs
/forward build-100 field:ctk3_w0kCMBigf7tgAgOp next:P7 lines:2+ hold:on preserve-b2b:on
```

Use `pc solutions` for distinct executable solutions and optional per-solution
probabilities. Use `pc path` for replay, `pc score` for scoring and `pc tiling`
for geometry. PC defaults to the largest feasible height from 1 through 24
based on occupied cells and available pieces. The explicit-height tiling and
failed-queue commands default to 4 rows. PC and Build probability accept empty
or disabled Hold. Build cover and supplied-solution evaluation also accept an
initial piece.

Use `forward build-100` to find common fields for every ordering in the supplied
queue set. All orders must have the same counts of each piece. This includes
`P7` and `[IOSZ]!` but excludes `P6` and `P5`. The supply is required. The command
uses the entire board, with optional B2B preservation. `lines` counts all rows
cleared over the full queue. Omit it or use `any` for no filter, `0` for no clears,
`2` for exactly two or `2+` for at least two. Recovery, pinned solutions
and detailed setup paths are unavailable on Discord.

Each result must match its declared engine contract.

For a multiline board omit the board option to open the guided form, or
enter a quoted or fenced field in a text message. A static search field is
10 cells wide. Plain grids use `#` for occupied cells and `_` for empty cells.
Use `grid:top-row/next-row` for a direct multirow argument. In Build
probability the target is a disjoint delta of cells to add to the base field.
For minimum-input evaluation select `finesse:inputs` on that command.

The Linux job service ships the GUI command subset of the CLI. The release
packager uses `cargo build --locked --release -p clearra-cli --no-default-features --features gui-only`.
Every request passes through the same command allow-list at the gateway,
executor and job runner. The worker applies its own CPU limits, output format
and artifact paths before launching the process.

There is no explicit image-generation command. CTK3, Fumen, and plain fields
accepted by a search command are rendered inside that command while its search
runs. The renderer preserves CTK3/Fumen colors, uses neutral gray for generic
occupancy, keeps the empty grid, and joins touching cells of the same tetromino
color with the GUI-style outer bevel. A page operation retains its own boundary
even when it touches the same field color. Distinct touching static pieces of
the same color cannot be separated when the source contains only cell colors
and no placement identity.

`/render-file` does not generate an image. With `image`, it accepts only a
Clearra preview message link or message ID from the current channel. Without
`image`, it reads at most the newest 500 messages in that channel and selects
the invoking user's newest valid preview first, then the channel's newest valid
preview. Before downloading, it retrieves the selected message again so an
expired signed attachment URL is replaced by the current URL. A successful
response exposes only the original GIF as a Discord File component: it has no
text content, embed, reply, forward, or `message_reference`. Deleted or
otherwise unavailable source attachments produce an error instead of a
substitute image.

For exact selection, the Message command is the primary slash-side UX:
right-click or long-press the preview, then choose `Apps -> Get original GIF`.
Discord does not reliably attach a replied-to message to a slash-command
interaction, so `/render-file image:` remains the explicit fallback rather than
pretending a slash command can inherit reply context.

## Active topology

```mermaid
flowchart TD
  S["Slash or modal"] --> G{"Registered command"}
  T["Prefixed text"] --> G
  G -->|No| X["No execution"]
  G -->|Yes| V{"Complete input"}
  V -->|No| M["Form or validation error"]
  V -->|Yes| P["Prepare canonical arguments"]
  P --> J["Cloud Run CPU job"]
  P -->|Static field| R["Oracle GIF preview"]
  J --> A["Verify result and attachments"]
  A --> D["Edit interaction or reply"]
  R --> D
  F["Original GIF request"] --> B["Check selected message"]
  B --> C["Return original file"]
```

Only `clearra-current-job` remains in the active Cloud Run request topology.
Oracle uses it for heavy slash and text searches. A job request contains only
curated Clearra arguments, an idempotency key, a deadline, and the separate job
bearer; it contains no Discord token, interaction token, webhook URL, raw user
ID, or channel credential.

[Discord production](../../.github/workflows/discord-deploy.yml) packages the
Linux CLI and CTK3 distribution from the same accepted commit, run and attempt
for `clearra-current-job`. The source rebuild and v0.5.1 compatibility images
serve separate diagnostic purposes.
The compute artifact, protocol, scaling, and authentication boundary are in
[CLOUD_RUN_JOB_SERVICE.md](./CLOUD_RUN_JOB_SERVICE.md).

The Discord application's **Interactions Endpoint URL must be empty**. An empty
value selects Gateway delivery. Do not replace it with an Oracle HTTP URL or the
`clearra-current-job` URL.

## Discord timing and lifecycle boundary

Discord requires the initial interaction response within three seconds. The
Oracle Gateway handler therefore returns response type `9` for an
incomplete-command Modal or type `5` (deferred channel message) before starting
a complete command or Modal submission. Opening a Modal starts no work. Clearra caps
`CLEARRA_INTERACTION_DEADLINE_MS` at 14 minutes so completion and error edits
retain one minute of safety inside Discord's 15-minute interaction-token
window.

The generic compatibility limit remains three minutes. Reverse PC searches use
five minutes; forward, build, spin, and setup-ranking searches use fifteen
minutes. The caller's absolute deadline always wins when it is earlier, so a
Discord interaction receives at most the 14-minute gateway budget. A complete
slash request starts the remote job and, when a static field is available, one
bounded worker-thread GIF concurrently. If rendering wins, Oracle posts the GIF
then retains its attachment in the final edit. If searching wins, Oracle waits
for bounded rendering and sends one combined response. A render failure never
cancels or invalidates the authoritative search.

PC commands use the reverse timeout class. Build, setup, forward and
spin-structure commands have dedicated timeout classes with a 15-minute
engine limit. Setup ranking also owns its progress notices.

For slash and text commands, `clearra-current-job` keeps `POST /jobs` open until
Clearra finishes. After admission it sends the response headers immediately
and JSON whitespace every 15 seconds, followed by one terminal JSON object.
This prevents independent HTTP headers/body idle timeouts from cancelling an
active search before its original absolute deadline. Heartbeats neither extend
that deadline nor start another execution; disconnecting the owning request
still cancels and drains its process. Each instance accepts one request and has no durable
distributed queue. The approved minimum of zero accepts cold-start latency;
expired, cancelled, overflowed, or terminated work fails closed instead of
starting after its useful Discord lifetime.

## Global slash-command synchronization

The synchronizer first reads the global catalog with complete localization
dictionaries. API reads use `cache: no-store`, `Cache-Control: no-cache,
no-store, max-age=0`, and `Pragma: no-cache`; redirects and conditional cache
responses cannot supply registration evidence. These policies cover the manual
registrar, release synchronization, independent readback, and rollback through
the shared REST client. An exact match is a no-op so routine releases do not churn
Discord command versions or client caches. A mismatch causes exactly one global
bulk overwrite, never one request per guild; the write response is verified,
then bounded readback polling must return the same command IDs, versions,
localizations, options, and choices before the sync reports success. A stale
readback never causes a second write. Removed choices, nested options, whole
localization maps, input limits, or permission restrictions count as changes;
only empty/reset server defaults are equivalent to omission. The transport also never replays an
ambiguous 5xx/network PUT: bounded GET readback decides whether that one write
landed. If an unmanaged USER or MESSAGE command exists, synchronization stops
instead of silently erasing it with Discord's all-types bulk-overwrite API.

Discord propagates a successful global update to every existing and future
installation. Its documented global-command read-repair handles commands a
client already knows about, but Discord exposes no API with which a bot can
invalidate a desktop client's local list of newly added commands. If one client
still shows an old list after API readback succeeds, retry an existing command
or reload that Discord client (`Ctrl+R` on desktop). Reloading is a user recovery
action, not an immediate-update guarantee. The slash picker is owned by Discord
and does not fetch its schema from Clearra's Pages site, service worker, Cloud
Run health endpoint, or attachment CDN. Discord documents instant updates for
guild commands and read-repair for global commands; Clearra keeps its global
installation/DM scope. See the [application-command registration contract](https://docs.discord.com/developers/interactions/application-commands#registering-a-command).
Do not delete and recreate
commands, mirror them into every guild, or repeat the bulk overwrite; those
paths increase version churn, command duplication, and permission drift.

Production synchronization succeeds only after the existing four-surface
observation gate. That step explicitly passes `GH_TOKEN` to its child processes
and holds `pages: read` for the Pages deployment API. Missing GitHub reader
authority fails before the Discord write. Pages/Cloud identity requests also
revalidate intermediary caches and retain their source/sequence URL parameters.
A later gate failure still restores the verified prior catalog, so a successful
command PUT alone does not mean the new command list remains deployed. Child
probe failures identify the surface and exit code without printing raw stderr.

For a manual sync from a trusted local terminal, use the masked compatibility
wrapper on Windows PowerShell 5.1 or newer:

```powershell
$env:DISCORD_APPLICATION_ID = "1533373054309371924"
try {
  pnpm --filter @clearra/discord-bot run register:commands:windows
} finally {
  Remove-Item Env:DISCORD_APPLICATION_ID -ErrorAction SilentlyContinue
}
```

At the `Discord bot token (Developer Portal > Bot > Token):` prompt, enter the
bot token from the application's **Bot** page. It is not the application ID,
public key, Discord password, or Google account password. The wrapper uses
`Read-Host -AsSecureString`, exposes the converted value only to the child Node
process, then removes it from the process environment. Never paste the token
into chat, source code, shell history, or a committed file.

Windows PowerShell 5.1 does not support `Read-Host -MaskInput`. If the literal
prompt `-MaskInput Discord bot token:` appears, cancel it and use the wrapper
above. PowerShell 7 supports `-MaskInput`, but the wrapper remains the preferred
version-independent path.

Discord displays a newly generated bot token only once. Reuse the current token
from the owner's password manager or secret store when one exists. **Reset
Token** creates a new token and invalidates the old one; update every existing
Oracle Gateway or other deployment that still uses the old token before relying
on a reset token.

Do not enable registration in the deployed service. Keep
`CLEARRA_REGISTER_COMMANDS=0` (the default). The Discord bot token is required
by the isolated registration step and Oracle Gateway. Bind it from each
deployment's secret manager rather than a literal environment value.
`clearra-current-job` receives its separate application bearer, not the Discord
token. Discord interaction IDs/tokens and both secret values are never part of a
job request.

For a release, the old `cloudbuild-command-sync.yaml` registration entry point
is not sufficient release evidence because its ephemeral build discards the
exact pre-mutation catalog. Use the tracked
`scripts/discord-command-catalog-release.mjs` path from a fresh extraction of
the canonical commit-byte archive only after the new runtime is deployed,
healthy, and serving traffic. It writes a canonical source catalog, persists an
independent prior GET before the one possible PUT, and seals an independent
readback report. `DISCORD_TOKEN` is environment-only; never pass it as an
argument or persist it. A conditional restore is authorized only when a fresh
GET still equals the exact post-sync digest and must itself seal the restored
readback. The complete sync, restore, 1,200-second four-surface observation,
and final manifest commands are pinned in `CLOUD_RUN_JOB_SERVICE.md`. The
observation spec must come from
`scripts/release/materialize-production-probe-spec.mjs`; it hash-binds the
Discord/Cloud/Pages adapter, the separate Oracle read-only owner, and the sealed
zero-traffic managed-secret `/jobs` candidate-smoke report without placing
either credential in the spec or report. A release must preserve this order:

```text
Oracle release -> Gateway/Modal/job verification -> command sync
```

Do not rebuild or redeploy `clearra-current-job` as part of command sync.

## Command picker language and server installation

The registered command schema keeps English as its default and currently supplies Korean
`name_localizations` and `description_localizations` for commands, subcommands,
options, and choices. Discord therefore shows `/경로`, `필드`, or `넥스트`
when that user's Discord client language is Korean. The interaction payload
still carries the default names such as `path`, `field`, and `next`.

The stored administrator language settings override the user's command-picker
language. ClearraBot's guided Modal and responses use
`explicit -> channel -> server -> Discord interaction locale -> global English`
preference resolution. Thus a Korean client gets a Korean Modal when no stored
override exists, while an English-configured channel remains English.

The full Gateway text/image feature set needs only these bot-role permissions:

- `VIEW_CHANNEL`;
- `SEND_MESSAGES`;
- `ATTACH_FILES`;
- `READ_MESSAGE_HISTORY` (`/render-file` history lookup, message hydration, and
  replies);
- `SEND_MESSAGES_IN_THREADS` (same behavior in threads).

Their combined permission integer is `274878008320`. Install ClearraBot for a
server with:

<https://discord.com/oauth2/authorize?client_id=1533373054309371924&scope=bot%20applications.commands&permissions=274878008320&integration_type=0>

The bot does not need Administrator, Manage Server, Manage Channels, Manage
Messages, or Manage Webhooks. Manage Channels/Manage Server/Administrator are
checked on the member invoking `/channel-settings` or `/server-settings`, not
granted to the bot.
`MESSAGE_CONTENT` is a separate privileged Gateway intent required for `$` and
`>` channel text commands; it is not an OAuth permission bit.

## Settings authorization

The two management commands enforce Discord's resolved interaction permissions
at execution time in addition to their registration defaults:

- channel scope requires `MANAGE_CHANNELS`;
- server scope requires `MANAGE_GUILD`;
- `ADMINISTRATOR` satisfies either scope;
- the Discord application owner is also a ClearraBot administrator by immutable
  user ID, independent of roles in the current server.

The Discord runtime does not resolve application ownership at startup. A valid
management request first uses the permissions already carried by the Discord
interaction. Only when those native permissions are insufficient does it
lazily request Discord's authenticated current application object; the result
is cached for at most five minutes and refreshed only by another privileged
check. An expired value is never used after a failed refresh. Help, search,
rendering, access-state admission, invalid settings requests, DMs, and native-
permission successes make no ownership request. For an additional tightly
controlled operator, `CLEARRA_DISCORD_ADMIN_USER_IDS` accepts a comma/space-
separated list of immutable Discord user snowflakes; usernames are rejected.
Configured IDs are checked without a network request. All slash settings
responses, including failures and status reads, are ephemeral.

`/channel-settings` registers `default_member_permissions=16` and
`/server-settings` registers `default_member_permissions=32`, both with only the
guild interaction context and the guild-install integration type. Discord
therefore omits them from an ordinary member's picker and from user-installed
contexts. Because Discord's registration permission gate cannot grant an
application owner a special cross-server exception, the exact unlisted
`$bot-control`/`>bot-control` recovery path preserves that role-independent bot-
administrator authority without per-guild registration or OAuth overwrites.
Authorization happens before a bounded one-active/two-pending recovery lane;
failed authorization is silent.
Discord's picker cannot see Clearra's internal bot-administrator list. A bot
administrator who also needs the slash entries must be granted a user/role
override by a server administrator under **Server Settings -> Integrations ->
ClearraBot**; Discord does not accept a bot token for that overwrite. The DM
`$bot-control help` path remains available without that per-server override.
Search and help commands remain available through ordinary Discord channel and
application-command permissions.

Oracle owns the Discord token and performs the same lazy owner lookup for the
small set of operations that actually require it.

## Cloud Run configuration

One Tokyo Cloud Run service is active in the request path:

- `clearra-current-job` owns authenticated `/jobs` execution for Oracle's heavy
  slash and `$`/`>` searches. It does not receive the Discord token.

The job-service contract is:

```text
CLEARRA_EXECUTABLE=/usr/local/bin/clearra
CLEARRA_SEARCH_TIMEOUT_MS=170000
CLEARRA_REVERSE_SEARCH_TIMEOUT_MS=300000
CLEARRA_FORWARD_SEARCH_TIMEOUT_MS=900000
CLEARRA_EXPECTED_VCPUS=8
CLEARRA_SEARCH_WORKERS_PER_SESSION=8
CLEARRA_USE_ALL_LOGICAL_PROCESSORS=1
CLEARRA_MAX_CONCURRENT_JOBS=1
CLEARRA_MAX_OUTPUT_BYTES=4194304
```

The managed job bearer is bound separately as `CLEARRA_JOB_TOKEN`. Oracle loads
the matching bearer from OCI Vault; no plaintext value belongs in either
deployment command or settings file.

Run the tracked `prepare-cloud-runtime-service-account.mjs` helper before the
exact-source build and again immediately before Cloud Run deployment. It reads
only IAM and Secret metadata, never a Secret version payload. It creates the
dedicated `clearra-current-job` service account only when absent and requires
zero project-level roles. It permits exactly one unconditional Secret binding:
`roles/secretmanager.secretAccessor` on `clearra-job-token`. Authority over
`discord-bot-token` or any other Secret fails closed, so the job tier cannot
inherit the Gateway's Discord credential access.

The universal boundary is the global catalog plus every supported regional Secret
catalog. The helper discovers a nonempty, unique location set with
`gcloud secrets locations list`, validates exact project ID-or-number and
location resource names, and enumerates every location. It pins global calls to
`https://secretmanager.googleapis.com/` and each regional list/IAM read to
`https://secretmanager.LOCATION.rep.googleapis.com/` with the subprocess-only
`CLOUDSDK_API_ENDPOINT_OVERRIDES_SECRETMANAGER` override; it never changes the
parent environment or persistent gcloud configuration. Only the global
`clearra-job-token` is job authority. A regional Secret with that same leaf ID
remains a non-job Secret and must be inaccessible. Any empty, malformed,
duplicate, wrong-project/location, unreadable, or partial catalog fails closed.

The active caller must be able to submit Cloud Build as `clearra-build`,
administer the public Cloud Run service, read the `clearra` Artifact Registry
repository, and act as both exact service accounts. The least-privilege roles
are Cloud Build Editor and Cloud Run Admin on the project, Artifact Registry
Reader on the repository, and Service Account User on the build and runtime
accounts. Metadata reads additionally need project Secret Manager Viewer and
Service Account Viewer; project Security Reviewer is an accepted consolidated
read grant and supplies the repository-policy read that Artifact Registry
Reader does not. Effective evaluation needs project Security Reviewer,
Deny Reviewer, and Service Usage Consumer. Group/domain policies also require the
corresponding Google Workspace `groups.read` or domain-admin visibility, and
principal-set policies need Browser; missing visibility becomes `UNKNOWN` and
fails closed.

Enable `policytroubleshooter.googleapis.com` as a separately approved
prerequisite; the helper never enables APIs. It requires
`gcloud projects get-ancestors` to remain exactly one `clearra-cloud` project row
and requires an empty
`PRINCIPAL_ACCESS_BOUNDARY` binding search for its exact numeric project before
and after preparation. The PAB search needs a custom read role containing
`resourcemanager.projects.searchPolicyBindings`; Project IAM Admin or Owner is a
broader alternative. The installed GA
`gcloud policy-intelligence troubleshoot-policy iam` result must say
`CAN_ACCESS` for `clearra-job-token` and `CANNOT_ACCESS` for every other Secret,
with exact principal/resource/permission identity and complete allow/deny
explanations.
Inherited or group access, any `UNKNOWN`, and every API/evaluation error abort.

Immediately after observing or creating the runtime account, the helper freshly
re-enumerates the complete inventory and rejects drift from its initial snapshot.
It then performs the direct and effective global/regional checks. This occurs
before any Secret binding write. When the direct global job binding is absent,
even that Secret must initially be `CANNOT_ACCESS`; inherited job access is rejected. An
existing exact direct job binding must already be `CAN_ACCESS`, while every
non-job Secret remains `CANNOT_ACCESS`. After the one permitted write, the
helper freshly re-enumerates all locations and catalogs, requires them to equal
the pre-binding snapshot, checks every direct/effective permission, and seals
the result with one more fresh enumeration so catalog drift fails closed.

First creation additionally needs Service Account Creator plus project-level
Service Account User. For the single job-Secret policy write, prefer a custom
role containing only `secretmanager.secrets.getIamPolicy` and
`secretmanager.secrets.setIamPolicy` on `clearra-job-token`; exact-Secret Secret
Manager Admin or Owner is broader. The helper verifies the caller's effective
`setIamPolicy` permission before writing, never grants caller authority, and
re-observes ambiguous IAM mutations before it reports success. The operator who
runs the separately approved one-time API command needs
`serviceusage.services.enable`, normally Service Usage Admin
(`roles/serviceusage.serviceUsageAdmin`). The deployment
caller itself keeps Service Usage Consumer; the bootstrap helper never enables
the API or requires the broader role.

Run that prerequisite command before the accepted-source deployment window:

```powershell
$projectId = "clearra-cloud"
gcloud services enable policytroubleshooter.googleapis.com --project=$projectId
if ($LASTEXITCODE -ne 0) { throw "Policy Troubleshooter API prerequisite failed" }
```

Production job execution is pinned to one search with an explicit ceiling of
eight workers; it does not derive that ceiling from the processor count visible
to Node during startup. `CLEARRA_EXPECTED_VCPUS=8` binds both the Node worker
partition and Rust execution-resource admission to the revision's `--cpu=8`
authority. Startup CPU boost is enabled, and the candidate's Node startup probe
was observed reporting nine logical processors; that runtime observation is not
the configured CPU authority. `CLEARRA_USE_ALL_LOGICAL_PROCESSORS=1` still
authorizes native Clearra to use the otherwise reserved final processor without
raising the independent `--auto-workers 8` ceiling. Native Clearra revalidates its
steady-state Linux affinity limit before creating the worker pool. A numeric
request above that hard limit is rejected rather than retried with an automatic
fallback. At four instances the service can run at most four searches and 32
workers in aggregate, although the current Oracle caller intentionally admits
only one remote job at a time. `CLEARRA_USE_ALL_LOGICAL_PROCESSORS=0` reserves
one processor per instance. Configurations with a different CPU limit or more
than one concurrent job require corresponding expected-vCPU and per-session
allocations.
Users cannot override the service policy with `--workers`, `--auto-workers`,
`--cpu-threads`, or `--use-all-cpu-threads`.

The service exposes `GET /health` and authenticated `POST /jobs`. The current
Oracle caller does not mint a Google identity token, so Cloud Run platform
invocation is public and the application bearer gates `/jobs`. The worker
re-applies command policy and starts Clearra with `shell: false`.
`/health` and every job response also expose the immutable full source commit,
engine build ID, and `clearra.search.contract.v2` revision. Oracle includes its
expected identity in every request and refuses a mismatched service before the
search starts.

## Tokyo job build and deployment shape

Production uses [the accepted image](./CLOUD_RUN_JOB_SERVICE.md#artifact-boundary)
in Tokyo (`asia-northeast1`). Cloud Build packages the verified Linux CLI and
CTK3 files with `Dockerfile.accepted-job-service` without recompiling either.

### Optional source rebuild for diagnostics

The following example uses a separate image tag to keep the production
`source-<commit>` tag bound to the accepted build.

```powershell
$projectId = gcloud config get-value project
$sourceCommit = "<full-40-character-git-commit>"
$repository = "daejunnom/Clearra"
$buildServiceAccount = "projects/$projectId/serviceAccounts/clearra-build@$projectId.iam.gserviceaccount.com"
$archiveRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("clearra-current-job-" + [Guid]::NewGuid().ToString("N"))
$archivePath = Join-Path $archiveRoot "source.tar.gz"
$configContext = Join-Path $archiveRoot "config"

if ($sourceCommit -cnotmatch '^[0-9a-f]{40}$') {
  throw "sourceCommit must be the full lowercase accepted commit SHA"
}
$resolvedCommit = (git rev-parse "$sourceCommit`^{commit}").Trim()
if ($LASTEXITCODE -ne 0 -or $resolvedCommit -cne $sourceCommit) {
  throw "sourceCommit does not resolve exactly to the accepted commit"
}
node apps/clearra-discord-bot/scripts/verify-accepted-source.mjs `
  --source-commit $sourceCommit `
  --repository $repository
if ($LASTEXITCODE -ne 0) { throw "accepted-source preflight failed" }

node apps/clearra-discord-bot/scripts/prepare-cloud-runtime-service-account.mjs `
  --project $projectId
if ($LASTEXITCODE -ne 0) { throw "Cloud runtime IAM bootstrap/preflight failed" }

try {
  New-Item -ItemType Directory -Path $configContext -Force | Out-Null
  node scripts/release/create-exact-source-archive.mjs `
    --source-commit $sourceCommit `
    --output $archivePath
  if ($LASTEXITCODE -ne 0) { throw "exact source archive failed" }
  tar -xzf $archivePath -C $configContext `
    apps/clearra-discord-bot/cloudbuild-current-job-service.yaml
  if ($LASTEXITCODE -ne 0) { throw "build config extraction failed" }

  $buildConfig = Join-Path $configContext "apps/clearra-discord-bot/cloudbuild-current-job-service.yaml"
  gcloud builds submit `
    --project=$projectId `
    --region=asia-northeast1 `
    --service-account=$buildServiceAccount `
    --config=$buildConfig `
    --substitutions="_REGION=asia-northeast1,_REPOSITORY=clearra,_IMAGE_NAME=clearra-current-job,_TAG=diagnostic-$sourceCommit,_SOURCE_COMMIT=$sourceCommit" `
    $archivePath
  if ($LASTEXITCODE -ne 0) { throw "Cloud Build submission failed" }
} finally {
  if (Test-Path -LiteralPath $archiveRoot) {
    Remove-Item -LiteralPath $archiveRoot -Recurse -Force
  }
}
```

`Dockerfile.current-job-service` uses Rust 1.98.1 on Bookworm and builds
`clearra-cli` from the archived commit with the default features and
`wasm-cpu-runtime`, matching the Linux CLI release recipe.
The root `.gcloudignore` deliberately reuses root-anchored `.gitignore` rules.
Do not replace them with global `**/target` or `**/coverage` exclusions:
`clearra-spin/src/target` and several `src/coverage` directories are tracked
Rust/C source modules, not generated output.

### Cloud Run service shape

Keep the Cloud Run service shape fixed during initial testing:

```text
Region:                 asia-northeast1 (Tokyo)
Ingress:                all; public invocation
Container port:         8080
Request concurrency:    1
Minimum instances:      0
Maximum instances:      4
CPU per instance:       8 vCPU
Memory per instance:    16 GiB
CPU allocation:         instance-based / no CPU throttling
Startup CPU boost:      enabled
```

Cloud Run's per-instance CPU maximum is eight vCPUs. A single 16-vCPU instance
is not available; use the approved 0--4 instances at eight vCPUs each.
Concurrency 1 and `CLEARRA_MAX_CONCURRENT_JOBS=1` make
execution serial only within each instance, not across the service. Each
instance owns its own in-memory queue and there is no global FIFO ordering.

A deployment template is:

```powershell
$projectId = gcloud config get-value project
$sourceCommit = "<same-full-40-character-accepted-commit>"
$serviceName = "clearra-current-job"
$jobBearerSecretVersion = "<numeric-enabled-Secret-version>"
$candidateSmokeReportPath = "<new-absolute-canonical-candidate-smoke-report-path>"
$priorRuntimeAuthorityKind = 'clearra.rollback.legacy-health-no-runtime.v1'
$oracleCandidateReleaseId = "<immutable-candidate-Oracle-release-ID>"
$oracleCandidateReleaseSha256 = "<candidate-Oracle-release-tree-SHA-256>"
$oracleRemoteWrapper = Join-Path (Get-Location) 'scripts/release/oracle/invoke-release-deploy-v080.ps1'
$oracleIdentityFile = '<approved-Oracle-identity-file>'
$deploymentVerifiedAfter = [DateTime]::UtcNow.ToString("o")
$deploymentNonce = [Convert]::ToHexString(
  [Security.Cryptography.RandomNumberGenerator]::GetBytes(32)
).ToLowerInvariant()
$oracleCandidateProofPath = "/run/clearra-deploy/clearra-oracle-candidate-$deploymentNonce.json"
$oracleRollbackProofPath = "/run/clearra-deploy/clearra-oracle-rollback-$deploymentNonce.json"
# The approved Oracle wrapper creates this runtime-only directory as root:root
# mode 0700 and rejects either nonce-bound proof path if it already exists.
# It is an authenticated private transport and maps each operation only to the
# tracked files in `/opt/clearra/releases/$scriptReleaseId`:
# `capture-rollback-authority` runs
# `apps/clearra-discord-bot/scripts/capture-oracle-rollback-authority.mjs`;
# `verify-candidate` activates the exact candidate, submits the fixed bounded
# Oracle-to-Cloud PC Job probe, then runs
# `produce-oracle-deployment-proof.mjs candidate` and
# `verify-oracle-candidate-proof.mjs`; `restore-prior-and-verify` runs
# `restore-oracle-release`, submits the same bounded probe to the restored Job
# URL, then runs `produce-oracle-deployment-proof.mjs rollback` and
# `verify-oracle-rollback-proof.mjs`. It passes only non-secret exact arguments
# plus the nonce and never prints credentials, settings contents, or job data.
# Before accepting any operation, the remote launcher and every mapped helper
# must be root:root mode 0755 regular non-symlink files. An ubuntu-owned,
# group/other-writable, or mode-0666 launcher is stale authority and must fail
# before capture, candidate activation, or service mutation.
# The explicit legacy authority kind is a one-time v0.7.4 migration bridge. It
# accepts only an exact `v0.7.4-<sha7>` Oracle release paired with
# `clearra-current-job-v075-<same-sha7>` and exactly the legacy
# `status`/`activeJobs`/`workerLimit` health profile. It never synthesizes a
# runtime identity. Future v2 rollbacks must instead explicitly use
# `clearra.rollback.runtime-identity.v1`; missing identity never falls back.
# Before every operation, the trusted wrapper independently computes the exact
# script-release tree digest (without executing candidate-supplied code), rejects
# dangling or out-of-tree links, and compares it with `--script-release-sha256`.

if ($sourceCommit -cnotmatch '^[0-9a-f]{40}$') {
  throw "sourceCommit must be the full lowercase accepted commit SHA"
}
node apps/clearra-discord-bot/scripts/prepare-cloud-runtime-service-account.mjs `
  --project $projectId
if ($LASTEXITCODE -ne 0) { throw "Cloud runtime IAM preflight drifted before deploy" }
$serviceBefore = gcloud run services describe $serviceName `
  --project=$projectId --region=asia-northeast1 --format=json | ConvertFrom-Json
$priorTraffic = @($serviceBefore.status.traffic | Where-Object { [int]$_.percent -eq 100 })
if ($priorTraffic.Count -ne 1 -or -not $priorTraffic[0].revisionName) {
  throw "Cloud Run must have exactly one prior 100-percent revision before candidate deployment"
}
$priorRevision = [string]$priorTraffic[0].revisionName

# Before any mutation, the authenticated private wrapper runs the tracked
# capture helper as root on Oracle. It returns only non-secret release/settings
# digests, explicit prior runtime-authority kind/digest, prior job URL, and
# backup path.
$priorCaptureJson = & $oracleRemoteWrapper `
  -Operation capture-rollback-authority `
  -ScriptReleaseId $oracleCandidateReleaseId `
  -ScriptReleaseSha256 $oracleCandidateReleaseSha256 `
  -PriorRevision $priorRevision `
  -PriorRuntimeAuthorityKind $priorRuntimeAuthorityKind `
  -DeploymentNonce $deploymentNonce `
  -IdentityFile $oracleIdentityFile
if ($LASTEXITCODE -ne 0) { throw "prior Oracle rollback authority capture failed" }
try { $priorCapture = $priorCaptureJson | ConvertFrom-Json } catch {
  throw "prior Oracle rollback authority capture returned invalid JSON"
}
if ($priorCapture.priorRevision -cne $priorRevision -or
    $priorCapture.deploymentNonce -cne $deploymentNonce -or
    $priorCapture.priorOracleReleaseId -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$' -or
    $priorCapture.priorOracleRelease -cne "/opt/clearra/releases/$($priorCapture.priorOracleReleaseId)" -or
    $priorCapture.priorOracleReleaseSha256 -cnotmatch '^[0-9a-f]{64}$' -or
    $priorCapture.priorOracleSettingsBackup -cnotmatch '^/etc/clearra-gateway/settings\.pre-v0\.8\.0-[0-9a-f]{64}$' -or
    $priorCapture.priorOracleSettingsSha256 -cnotmatch '^[0-9a-f]{64}$' -or
    $priorCapture.priorRuntimeAuthorityKind -cne $priorRuntimeAuthorityKind -or
    $priorCapture.priorRuntimeAuthoritySha256 -cnotmatch '^[0-9a-f]{64}$' -or
    $priorCapture.priorJobUrl -cnotmatch '^https://[^/]+/jobs$') {
  throw "prior Oracle rollback authority capture is incomplete"
}
$priorOracleRelease = [string]$priorCapture.priorOracleRelease
$priorOracleReleaseId = [string]$priorCapture.priorOracleReleaseId
$priorOracleReleaseSha256 = [string]$priorCapture.priorOracleReleaseSha256
$priorOracleSettingsBackup = [string]$priorCapture.priorOracleSettingsBackup
$priorOracleSettingsSha256 = [string]$priorCapture.priorOracleSettingsSha256
$priorRuntimeAuthorityKind = [string]$priorCapture.priorRuntimeAuthorityKind
$priorRuntimeAuthoritySha256 = [string]$priorCapture.priorRuntimeAuthoritySha256
$priorJobUrl = [string]$priorCapture.priorJobUrl

# Bracket the stable-URL health observation with the exact immutable revision.
# Any concurrent traffic drift invalidates the captured authority before deploy.
$serviceAfterCapture = gcloud run services describe $serviceName `
  --project=$projectId --region=asia-northeast1 --format=json | ConvertFrom-Json
$priorTrafficAfterCapture = @($serviceAfterCapture.status.traffic | Where-Object {
  [int]$_.percent -eq 100
})
if ($priorTrafficAfterCapture.Count -ne 1 -or
    $priorTrafficAfterCapture[0].revisionName -cne $priorRevision) {
  throw "prior Cloud revision changed during rollback authority capture"
}

# The tracked helper resolves the mutable source tag to one Artifact Registry
# image@sha256 before mutation, deploys only that digest, pins the numeric Secret
# version, and independently reads back service/revision identity, resources,
# Secret reference, and exact tagged zero-traffic isolation.
$candidateJson = & node scripts/release/cloud/candidate-release-v080.mjs deploy `
  --project $projectId `
  --source-commit $sourceCommit `
  --prior-revision $priorRevision `
  --job-bearer-secret-version $jobBearerSecretVersion
if ($LASTEXITCODE -ne 0) { throw "canonical zero-traffic candidate deployment failed" }
try { $candidate = $candidateJson | ConvertFrom-Json } catch {
  throw "canonical zero-traffic candidate deployment returned invalid JSON"
}
$candidateRevision = "clearra-current-job-v080-$($sourceCommit.Substring(0, 7))"
$candidateTag = "candidate-$($sourceCommit.Substring(0, 7))"
if ($candidate.contract -cne 'clearra.cloud.zero-traffic-candidate.v1' -or
    $candidate.sourceCommit -cne $sourceCommit -or
    $candidate.projectId -cne $projectId -or
    $candidate.region -cne 'asia-northeast1' -or
    $candidate.service -cne $serviceName -or
    $candidate.priorRevision -cne $priorRevision -or
    $candidate.candidateRevision -cne $candidateRevision -or
    $candidate.candidateTag -cne $candidateTag -or
    $candidate.candidateUrl -cnotmatch '^https://[^/]+\.run\.app$' -or
    $candidate.imageDigest -cnotmatch '^asia-northeast1-docker\.pkg\.dev/[^/]+/clearra/clearra-current-job@sha256:[0-9a-f]{64}$' -or
    [string]$candidate.jobBearerSecretVersion -cne $jobBearerSecretVersion) {
  throw "canonical zero-traffic candidate authority is incomplete"
}
$candidateUrl = [string]$candidate.candidateUrl
$candidateImage = [string]$candidate.imageDigest
$candidateImageDigest = $candidateImage.Substring($candidateImage.LastIndexOf('@') + 1)
$oracleCandidateSettingsSha256 = (& node `
  scripts/release/oracle/candidate-settings-v080.mjs `
  --source-commit $sourceCommit `
  --candidate-url $candidateUrl `
  --hash-only).Trim()
if ($LASTEXITCODE -ne 0 -or
    $oracleCandidateSettingsSha256 -cnotmatch '^[0-9a-f]{64}$') {
  throw "canonical Oracle candidate settings authority failed"
}
$health = Invoke-RestMethod -Method Get -Uri "$candidateUrl/health"
if ($health.runtime.sourceCommit -cne $sourceCommit -or
    $health.runtime.engineBuildId -cne $sourceCommit -or
    $health.runtime.contractSchemaVersion -cne 'clearra.search.contract.v2' -or
    $health.runtime.supplySemanticsId -cne 'clearra.supply.projected-terminal-lookahead.v1' -or
    $health.runtime.artifactSchemaVersion -cne 'clearra.solution-data.v1') {
  throw "candidate health runtime identity mismatch"
}

# The same helper now creates one ephemeral Cloud Run Job with the same immutable
# image, injects only the same numeric managed Secret version, invokes the tagged
# zero-traffic `/jobs` endpoint, binds the completed execution-specific log
# attestation, seals the control-plane hashes, and removes the Job. No bearer is
# read by or exported to the operator process.
node scripts/release/cloud/candidate-release-v080.mjs smoke `
  --project $projectId `
  --source-commit $sourceCommit `
  --prior-revision $priorRevision `
  --job-bearer-secret-version $jobBearerSecretVersion `
  --image-digest $candidateImage `
  --candidate-url $candidateUrl `
  --output $candidateSmokeReportPath
if ($LASTEXITCODE -ne 0) { throw "managed zero-traffic candidate smoke failed" }

# Confirm Ready/startup/error logs, resource/spec parity, and an unchanged IAM
# policy. This is an authenticated remote boundary, not a local `sudo`: the
# approved wrapper connects to Oracle without printing credentials, atomically
# activates the immutable candidate release/settings, waits for a real `/pc path`,
# and invokes the tracked candidate producer and one-shot consumer as root. The
# producer observes the active symlink/tree digest, settings digest and all-five
# configuration, current PID/cwd, READY record, and fresh successful operation.
& $oracleRemoteWrapper `
  -Operation verify-candidate `
  -ScriptReleaseId $oracleCandidateReleaseId `
  -ScriptReleaseSha256 $oracleCandidateReleaseSha256 `
  -Proof $oracleCandidateProofPath `
  -SourceCommit $sourceCommit `
  -CandidateUrl $candidateUrl `
  -CandidateRevision $candidateRevision `
  -OracleReleaseId $oracleCandidateReleaseId `
  -OracleReleaseSha256 $oracleCandidateReleaseSha256 `
  -OracleSettingsSha256 $oracleCandidateSettingsSha256 `
  -DeploymentNonce $deploymentNonce `
  -VerifiedAfter $deploymentVerifiedAfter `
  -IdentityFile $oracleIdentityFile
$candidateOracleExit = $LASTEXITCODE
if ($candidateOracleExit -ne 0) {
  # Cloud still serves the prior revision. Restore and freshly verify the exact
  # captured Oracle authority before aborting this deployment.
  $preCutoverRollbackVerifiedAfter = [DateTime]::UtcNow.ToString("o")
  & $oracleRemoteWrapper `
    -Operation restore-prior-and-verify `
    -ScriptReleaseId $oracleCandidateReleaseId `
    -ScriptReleaseSha256 $oracleCandidateReleaseSha256 `
    -PriorRelease $priorOracleRelease `
    -PriorReleaseId $priorOracleReleaseId `
    -PriorReleaseSha256 $priorOracleReleaseSha256 `
    -PriorSettingsBackup $priorOracleSettingsBackup `
    -PriorSettingsSha256 $priorOracleSettingsSha256 `
    -PriorRuntimeAuthorityKind $priorRuntimeAuthorityKind `
    -PriorRuntimeAuthoritySha256 $priorRuntimeAuthoritySha256 `
    -PriorJobUrl $priorJobUrl `
    -PriorRevision $priorRevision `
    -Proof $oracleRollbackProofPath `
    -DeploymentNonce $deploymentNonce `
    -VerifiedAfter $preCutoverRollbackVerifiedAfter `
    -IdentityFile $oracleIdentityFile
  if ($LASTEXITCODE -ne 0) {
    throw "candidate Oracle failed and exact prior Oracle restore was not verified; keep the service stopped for manual recovery"
  }
  throw "candidate Oracle verification failed; exact prior Oracle authority was restored and Cloud traffic was not changed"
}

gcloud run services update-traffic $serviceName `
  --project=$projectId `
  --region=asia-northeast1 `
  --to-revisions="$candidateRevision=100"
if ($LASTEXITCODE -ne 0) { throw "candidate traffic cutover failed" }

$serviceAfter = gcloud run services describe $serviceName `
  --project=$projectId --region=asia-northeast1 --format=json | ConvertFrom-Json
$activeAfter = @($serviceAfter.status.traffic | Where-Object { [int]$_.percent -eq 100 })
$candidateTaggedAfter = @($serviceAfter.status.traffic | Where-Object {
  $_.tag -eq $candidateTag -and $_.revisionName -eq $candidateRevision -and $_.url -eq $candidateUrl
})
if ($activeAfter.Count -ne 1 -or $activeAfter[0].revisionName -ne $candidateRevision -or
    $candidateTaggedAfter.Count -ne 1) {
  throw "candidate did not become the sole 100-percent revision with its exact tagged URL preserved"
}
```

Both scale pairs are intentional. `--min=0` and `--max=4` set service-level
limits; `--min-instances=0` and `--max-instances=4` set revision-level limits.
Setting only `--max=4` can leave the active revision capped at three. Verify the
service and candidate revision separately before the explicit traffic mutation.
A candidate failure leaves `$priorRevision` at 100 percent. Keep Oracle pinned
to the exact tagged `$candidateUrl/jobs` through command sync and the pre-sync
rollback window; stable-URL rebinding is forbidden during that window. If a
post-cutover gate fails **before command sync**, restore both authorities:

```powershell
$rollbackVerifiedAfter = [DateTime]::UtcNow.ToString("o")
gcloud run services update-traffic $serviceName `
  --project=$projectId `
  --region=asia-northeast1 `
  --to-revisions="$priorRevision=100"
if ($LASTEXITCODE -ne 0) { throw "prior Cloud revision rollback failed" }

$serviceRolledBack = gcloud run services describe $serviceName `
  --project=$projectId --region=asia-northeast1 --format=json | ConvertFrom-Json
$activeRolledBack = @($serviceRolledBack.status.traffic | Where-Object { [int]$_.percent -eq 100 })
if ($activeRolledBack.Count -ne 1 -or $activeRolledBack[0].revisionName -ne $priorRevision) {
  throw "prior Cloud revision did not become the sole 100-percent revision"
}

# Through the same authenticated remote boundary, restore the captured release
# and settings with the tracked helper. The wrapper then waits for a real
# bounded `/pc path`, runs the trusted rollback producer, and consumes its root-only
# proof. Failure leaves the Oracle service stopped instead of running mixed or
# unverified state.
& $oracleRemoteWrapper `
  -Operation restore-prior-and-verify `
  -ScriptReleaseId $oracleCandidateReleaseId `
  -ScriptReleaseSha256 $oracleCandidateReleaseSha256 `
  -PriorRelease $priorOracleRelease `
  -PriorReleaseId $priorOracleReleaseId `
  -PriorReleaseSha256 $priorOracleReleaseSha256 `
  -PriorSettingsBackup $priorOracleSettingsBackup `
  -PriorSettingsSha256 $priorOracleSettingsSha256 `
  -PriorRuntimeAuthorityKind $priorRuntimeAuthorityKind `
  -PriorRuntimeAuthoritySha256 $priorRuntimeAuthoritySha256 `
  -PriorJobUrl $priorJobUrl `
  -PriorRevision $priorRevision `
  -Proof $oracleRollbackProofPath `
  -DeploymentNonce $deploymentNonce `
  -VerifiedAfter $rollbackVerifiedAfter `
  -IdentityFile $oracleIdentityFile
if ($LASTEXITCODE -ne 0) {
  throw "prior Oracle rollback was not freshly verified; keep the service stopped for manual recovery"
}
```

The five-field v2 identity is deliberately incompatible with the previous
three-field caller. For a no-downtime migration, validate the tagged zero-
traffic candidate first, switch the new Oracle release to that candidate URL
with all five expected fields, and verify Gateway readiness plus one bounded
end-to-end job before the `update-traffic` command above. Keep Oracle on the
exact tag through command synchronization and the pre-sync rollback window;
stable-URL rebinding is forbidden in that window. If Oracle activation
fails before traffic moves, restore the old Oracle; the prior Cloud revision is
still serving 100 percent.

After global command synchronization, the rollback recipe above is no longer
authorized. Reverting then requires separately accepted backward-compatible
command-schema evidence and an exact command-catalog restore.

Keep `CLEARRA_EXPECTED_VCPUS=8` and
`CLEARRA_SEARCH_WORKERS_PER_SESSION=8` for the single-session 8-vCPU Cloud Run
service. Startup CPU boost is enabled, while startup-time runtime probes can
still differ from the configured CPU limit; the candidate's Node probe was
observed reporting nine. An allocation derived from that observation can
therefore over-request native workers. The explicit vCPU authority keeps Node
partitioning and Rust admission
on the deployed CPU limit, while the worker bound preserves all eight service
vCPUs and native Clearra independently validates the affinity ceiling at every
worker-pool boundary. `CLEARRA_USE_ALL_LOGICAL_PROCESSORS=1` must therefore
always preserve the native `--use-all-cpu-threads` authority; it is not
re-derived from Node's temporarily inflated startup count. Configurations with
a different CPU limit or multiple concurrent searches must use the corresponding
expected-vCPU and bounded per-session numbers.

Set Oracle's `CLEARRA_JOB_URL` to the `clearra-current-job` URL plus `/jobs`.
Leave the Discord application's **Interactions Endpoint URL empty** so all
application interactions arrive through Oracle Gateway. Never point it at the
job service.

## Oracle text and image path

Oracle owns slash, Modal, Message-command, `$`/`>` message ingress, and standalone
document rendering. For search commands, Oracle starts the bounded command-field
render and the proxied `clearra-current-job` search concurrently. Render-first
delivery posts the preview and later retains it in the final edit; search-first
delivery waits for the bounded render and posts one combined response. Rendering
failure cannot fail the search.

There is no explicit image-generation command. Static CTK3, v115 Fumen, and
plain fields are rendered inside their search command and never enter ambient
standalone detection. Standalone CTK3/Fumen
messages also render automatically; a standalone plain field must be the whole
plain message or whole fenced block and contain exactly 10 `#`/`_` cells per
row for 1–24 rows. A Fumen page comment is rendered in a bounded caption area
below the field on the matching GIF frame.

`/render-file [image:<same-channel message link|ID>]`, `Apps -> Get original
GIF`, `$render-file [image]`, and `>render-file [image]` are handled by Oracle. A
no-image text command sent as a reply selects that replied-to preview. All forms
only recover an existing preview GIF. Non-reply omission
scans at most 500 recent messages, preferring the caller's latest preview and
then the channel's latest. The selected message is fetched again before its
signed URL is downloaded, and success returns the GIF as a file-only, non-reply
message.

Oracle GIF encoding runs in a bounded worker thread rather than the Gateway
event loop for slash, text, and standalone fields. A live image-display failure
pointed to Discord's media-proxy layer rather than GIF generation or Clearra computation, so rendering
stays beside the Discord owner instead of moving to `clearra-current-job`.
Large-image rendering is still disabled pending separate load tests.

The committed unit enables text commands in all accessible channels with the
explicit `CLEARRA_ORACLE_ALLOW_ALL_TEXT_CHANNELS=1` safety switch. Unknown
commands, external bots/webhooks, oversized inputs, user worker switches,
duplicate work, and excess queue work remain rejected. `$help`/`>help` share the
slash help pages. Omitted PC lines select one target. An Oracle ingress slot is held
through the complete
render/search/send lifecycle, and integrated automatic followups are not sent
back through the legacy self-result renderer. Text mode requires the Developer
Portal's privileged Message Content Intent.

When Clearra and Sfinder-man intentionally coexist, list those guilds in
`CLEARRA_ORACLE_SFINDER_MAN_GUILD_IDS`. Clearra decides ownership before queue
admission, document decoding, attachment download, search, or rendering:
Sfinder-man owns user text commands and ambient Fumen/CTK3 rendering in those
guilds. Clearra still owns its private `bot-control` and `render-file` recovery
commands, slash commands, context-menu recovery, and its own generated-result
rendering. Delegated work is a neutral terminal outcome rather than a failure.

## Oracle and remote execution settings

The active Oracle settings are:

```text
NODE_ENV=production
CLEARRA_ORACLE_RENDER_ENABLED=1
CLEARRA_ORACLE_TEXT_ENABLED=1
CLEARRA_ORACLE_ALLOW_ALL_TEXT_CHANNELS=1
# Optional comma/space-separated guild IDs where Sfinder-man owns text/render.
CLEARRA_ORACLE_SFINDER_MAN_GUILD_IDS=<guild IDs>
CLEARRA_JOB_URL=https://<clearra-current-job service>/jobs
CLEARRA_EXPECTED_JOB_SOURCE_COMMIT=<full-40-character-git-commit>
CLEARRA_EXPECTED_ENGINE_BUILD_ID=<same-full-40-character-git-commit>
CLEARRA_EXPECTED_JOB_CONTRACT_REVISION=clearra.search.contract.v2
CLEARRA_EXPECTED_SUPPLY_SEMANTICS_ID=clearra.supply.projected-terminal-lookahead.v1
CLEARRA_EXPECTED_ARTIFACT_SCHEMA_VERSION=clearra.solution-data.v1
CLEARRA_WORKER_AUTHORITY=remote
CLEARRA_MAX_CONCURRENT_REMOTE_JOBS=1
CLEARRA_SEARCH_TIMEOUT_MS=180000
CLEARRA_REVERSE_SEARCH_TIMEOUT_MS=300000
CLEARRA_FORWARD_SEARCH_TIMEOUT_MS=900000
CLEARRA_INTERACTION_DEADLINE_MS=840000
CLEARRA_SETUP_PROGRESS_NOTICE_MS=300000
```

The root-owned Oracle settings file contains only OCI Vault Secret identifiers
and non-secret runtime settings. The wrapper fetches the Discord bot token, job
bearer, and private administration keys at `CURRENT`, decodes them only in
memory, exports them to Node, and writes or prints none of their values.
