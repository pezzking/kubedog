# Working on Kubedog

Kubedog is written in Rust with [egui](https://github.com/emilk/egui) / eframe. You need Rust (stable):
<https://rustup.rs>. The tests need no cluster.

## Build and run

```sh
cargo run                 # build and start (debug build; libraries are optimised, see Cargo.toml)
cargo build --release     # optimised build: target/release/kubedog
cargo test                # unit tests
target/release/kubedog --version
```

Tests never start the computer's own kubectl, oc, helm or kubectl-cnpg (`Kubectl::detect` finds none in a test), so
they never read your kubeconfig or reach a cluster; a test that needs one names a stand-in with `KUBEDOG_KUBECTL`.
When several people or tools build at once, give each its own `CARGO_TARGET_DIR`, so they don't relink and run the
same test program in one folder.

## Shared controls

Reuse existing components across Kubedog wherever the interaction is the same. Extend the shared component
before adding a page-specific version. Use `dropdown::menu` for menu buttons and `dropdown::list` for lists
anchored to a text field. Use the same headings and rows in related menus. Show a tooltip for clipped text
or a control that needs explanation. Keep popup borders, padding, corner radius and shadow in the theme.
Check the result in dark and light themes, at a compact width and with larger text.

Use `KUBEDOG_SHOT_FILTERHISTORY=1` on a list screenshot to preview Recent filters with sample entries.

## Making a release

```sh
scripts/release.sh --build-only   # builds and packs all five in target/dist; nothing leaves this computer
scripts/release.sh --build-only --notarize   # the same, and the Mac app goes to Apple for its check; nothing is published
scripts/release.sh                # the same, then asks, then Apple's check, then uploads
```

It runs on a Mac (a Mac build can only be made on one) and builds the Linux and Windows programs from there; what
it needs once is at the top of the script. The version is the one in `Cargo.toml`: raise it first. After the
question it has Apple check the Mac app, tags the version here, makes a release on GitHub with the five downloads, the
Mac disk image, the Windows installer and `SHA256SUMS`, and writes the Homebrew formula and cask. The Mac program is
signed with the "Developer ID Application" certificate in the keychain (found by its kind; no name is in the script) and
comes as `Kubedog.app` in a `.dmg`; what that needs once is at the top of the script too. Notes for
a release go in `plans/releasenotes/release-notes-<version>.md`. Names that must never appear in a program go, one per line, in
`plans/never-publish.txt`; the script stops when it finds one. It also stops when a program holds the home folder,
the source folder (including its resolved path) or `/Users/<name>/`, written with slashes, backslashes or underscores
as UTF-8 or UTF-16. The Windows amd64 program is stripped of its symbols, as their names held the build folder's path.

## Platforms

Kubedog is built for macOS (Apple silicon), Linux (amd64, arm64) and Windows (amd64, arm64). It's used daily on
**macOS**. The Linux builds have been seen to start on Debian 11; the Windows builds haven't been tried on a Windows
computer yet. Settings are kept where each system expects them: `~/Library/Application Support/Kubedog`,
`~/.config/kubedog` (or `$XDG_CONFIG_HOME`), `%APPDATA%\Kubedog`.

A few parts are still written for macOS and need work on the other two:

| Where | What is macOS-only | What to do on Linux / Windows |
|---|---|---|
| `src/menu.rs` (+ `muda` in `Cargo.toml`) | The menu bar | Already skipped elsewhere (`cfg(target_os = "macos")`); `muda` also supports Windows and Linux (GTK) if wanted |
| `src/app/clusters.rs` `browse_kubeconfig`, `src/app/packets.rs` | File picker via `osascript` | A native dialog crate such as `rfd`; until then the path is typed |
| `src/app/terminal.rs` | External terminal apps started with `open -a` and a zsh script | Per-platform launchers (`x-terminal-emulator`, Windows Terminal `wt`, ...) |
| `src/app.rs` (context shell) | The local shell: zsh on macOS, `$SHELL` on Linux | `powershell`/`cmd` on Windows |
| `src/app.rs` (port forwards) | "Open in browser" uses `/usr/bin/open` | `xdg-open` on Linux, `start` on Windows |
| `src/app.rs` `raw_input_hook` | Menu "Paste" reads `pbpaste` | Only used by the macOS menu; nothing needed |
| `src/main.rs` | macOS window options (transparent title bar) | Harmless elsewhere |

The pod shell (`kubectl exec`), port forwards, logs and every list go through `kubectl` and are not
platform-specific.

## Where things are

| File | What it does |
|---|---|
| `src/main.rs` | Starts the program, opens the window, `--screenshot` mode |
| `src/app.rs` | The window: start-up, background work, lists, object pages, dialogs, settings storage, shortcuts |
| `src/app/clusters.rs` | Start page, kubeconfig files, cluster names, namespaces per cluster |
| `src/app/relogin.rs` | A cluster whose login has ended: the card that says so, and `oc login --web` for OpenShift |
| `src/app/update.rs` | Asking GitHub every four hours for the newest version, saying how to update, and Air-gapped (never asking; the notice when switching on by itself pauses channels) |
| `src/app/settings.rs` | The Settings page (General, Clusters with the kubeconfig files, component configuration under Superpowers, Terminal, Logs, Shortcuts, About) |
| `src/app/dash.rs` | Cluster and Workloads overview dashboards |
| `src/app/nodeview.rs` | A node's page: gauges, history, allocation, busiest pods |
| `src/app/columns.rs` | Which columns a list shows and their order, the drag-and-drop column menu, the top-right icons |
| `src/app/pod.rs` | A pod's Overview (health, container cards, start) and Containers tab |
| `src/app/podxray.rs` | The X-ray: ways in (ingresses, OpenShift and Gateway API routes), services, containers, what it holds |
| `src/app/podnet.rs` | A pod's Network and Environment tabs |
| `src/app/podplace.rs` | A pod's Scheduling and What if tabs |
| `src/app/podfiles.rs` | A pod's Storage and Files tabs |
| `src/app/crds.rs` | Custom resources: sidebar tree, lists (printer columns, a small JSONPath reader), object pages |
| `src/app/pg.rs` | Postgres clusters run by CloudNativePG |
| `src/app/hive.rs` | The Pod Hive, nodes seen from pods, sizing advice, the account's rights |
| `src/app/grafana.rs` | The Grafana option: its settings, certificates, queries and pages |
| `src/app/aqua.rs` | The Aqua Security option: its settings (certificates as for Grafana), the login and token, image names matched to Aqua's registries, the page per namespace and an image's vulnerabilities |
| `src/app/login.rs` | Reading from services with the login in their secret (port forward + curl), the Superpowers sidebar section |
| `src/app/elastic.rs`, `src/app/pulsar.rs` | The Elasticsearch and Pulsar pages |
| `src/app/redis.rs` | Redis and Valkey found by their pods (image or command, grouped per workload, an operator's instance once), what the exporter says after "Look inside", the instance cards on the Redis operator's page |
| `src/app/redis/judge.rs` | Redis, what decides (all tested): images and versions, arguments, roles, password evidence, figures from the readings kept, the red rules and the verdict |
| `src/app/redis/view.rs` | Redis, drawing: the cards and an instance's page |
| `src/app/vllm.rs` | vLLM model servers: found by image or command, what's asked of their pods after "Look inside" (health, metrics, log tail), the front page and a model's page wired to the app |
| `src/app/vllm/judge.rs` | vLLM, what decides (no drawing, all tested): log rules and loading progress, what each argument means, quantiles and rates from the readings kept, the verdict and what to do, GPUs per node, KServe and inference-pool links |
| `src/app/vllm/view.rs` | vLLM, drawing: the cards of the front page, a model's page |
| `src/app/dex.rs` | Dex login server: found by image or command, the config's file and where it comes from, what's asked after "Look inside", a Secret read only by a click, the front page and a Dex's page wired to the app |
| `src/app/dex/config.rs` | Dex, the config reader: a mini YAML reader that drops values of secret-looking keys as it parses and gives a typed summary (tested that no secret is kept) |
| `src/app/dex/judge.rs` | Dex, what decides (no drawing, all tested): log rules and clean-up of lines, readings to figures, keys by id, where the storage is, notes, the verdict and what to do |
| `src/app/dex/view.rs` | Dex, drawing: the cards of the front page, a Dex's page |
| `src/app/aido.rs` | Changes an AI's answer proposes (restart, scale), checked and shown as buttons that open the usual dialog |
| `src/app/security.rs` | Security > Findings: findings from the lists (pure checks), namespaces by points, workloads by points, how to fix each kind |
| `src/app/access.rs` | Security > Access: who may do what, from roles and bindings (was a tab of Readiness) |
| `src/app/secpage.rs` | Security as one superpower: the tabs (Findings, Access, Images = `View::Aqua`, Policies = the `policies` operator page), the strip at the top of each, the one sidebar entry, search entries, the switches under Security in Settings |
| `src/app/silo.rs` | Silo and MinIO: health, space, buckets and drives, read from its health addresses and its metrics |
| `src/app/face.rs` | The top of every object's page: health in a sentence, conditions, facts |
| `src/app/work.rs` | Workload pages |
| `src/app/objects.rs` | Pages of all other kinds, and the workloads summary and map |
| `src/app/powers.rs` | Superpowers: Auto, On, Off, and finding out what's there |
| `src/app/ops.rs`, `argo.rs` (the deciding functions) with `argoview.rs` (drawing), `flux.rs`, `flagger.rs`, `opsec.rs`, `opinfra.rs`, `opnet.rs`, `opbackup.rs` (backups), `look.rs` (the "needs a look" card), `pg/front.rs` (Postgres list and verdicts), `releases/gitops.rs` | Operators' pages |
| `src/app/attention.rs` | Needs a look: what each superpower hands over (`SOURCES`), the order, the page |
| `src/app/opwhy.rs` (the rules: failure messages to why and what to do, conditions, pods behind an object; tested) with `opwhyview.rs` (the generic page and the "Needs a look" card) | Why and what to do for Kafka, Redis, MongoDB, RabbitMQ, Tekton, Policies, Crossplane, Longhorn, MetalLB, Keycloak, Flux and External Secrets |
| `src/app/incident.rs`, `detect.rs`, `loghunt.rs`, `connect.rs`, `compare.rs` | Incident Room (its own tabs) |
| `src/app/roomtabs.rs` | The Incident Room as one page: which tabs there are (Needs a look, Ai Agent, the room's six), the one sidebar entry, the strip the three pages share (`View::Needs`, `View::Agent`, `View::Incident` stay as the tabs' pages) |
| `src/app/picks.rs` | Several rows of a list at once |
| `src/app/live.rs` | Lists read as they download and kept current by a watch (`kubectl get --raw`): the paths per kind, the reader of a list that is still arriving, the watches and what ends them |
| `src/app/kept.rs` | The rows of the lists as they were last time, kept on this computer when switched on |
| `src/app/logfind.rs` | The logs' filter box: the text looked for, "Highlight only", going to the next and the previous line with the text |
| `src/app/logsave.rs` | Saving a log as a file in Downloads: what's shown, only the lines with the filter's text, or a fresh read from the cluster; the kubectl arguments of a log (shared with the page), the file's name, the Download menu |
| `src/app/split.rs` | Logs of 2 to 4 ticked pods on one page: the division, the shared controls, merged and in step by time |
| `src/app/splitshell.rs` | Shells in 2 to 4 pods on one page, each with its own input |
| `src/app/readiness.rs` | Readiness: Upgrade, Drain, Expiry, Efficiency, Old config |
| `src/app/upgrade.rs` | Readiness > Upgrade: the ready-to-upgrade checks (old APIs, budgets, nodes, certificates) and the one answer |
| `src/app/certwhy.rs` | Certificates: why one is stuck (request, order, challenge, issuer) with what to do, and what uses its secret |
| `src/app/alerts.rs` | Monitoring > Alerts: firing alerts by the workload they're about, what each means and what to do |
| `src/app/monitoring.rs` | Monitoring: one sidebar entry and one page with the tabs Alerts, Prometheus (`opnet.rs`) and Nodes (`grafana.rs`); which tabs there are (`prom`, `grafana` switches), the old pages as their tabs, search and favourites |
| `src/app/nodeloss.rs` | Readiness > Drain: can the cluster lose any one node, apps with all pods on one node |
| `src/app/efficiency.rs` | Readiness > Efficiency: CPU and memory in use, reserved but idle, never reserved; namespaces by what they don't use; who asks for too much or too little; suggestions only from a day in Prometheus |
| `src/app/gpuwait.rs` | GPU page: why a pod or device claim waits for a GPU (none left or none fits), device claims, slices and classes |
| `src/app/oldconfig.rs` | Pods running old config: Readiness > Old config and the card on a workload's page |
| `src/app/shells.rs` | Shell: terminals set up for a cluster, the question before changes, the ready commands |
| `src/app/favs.rs` | Favorite pages in the sidebar |
| `src/app/filters.rs` | The last ten filters of the Filter box, offered under it |
| `src/app/bycluster.rs` | The strip over a list with several clusters open: rows per cluster in its colour, a click to see one alone |
| `src/app/chips.rs` | The Filter box's chips (`namespace:shop status:crash`): taking the text apart, matching rows, what's offered while typing |
| `src/app/logfields.rs` | Log lines as fields (JSON, logfmt) with the "Fields" switch, and marked lines with their list |
| `src/app/scope.rs` | Which namespaces a cluster is read in: asks once whether the account may read all; every read across namespaces goes through `reach()` |
| `src/app/secrets.rs` | Secrets without their values: the list asks for names, types and key names; one secret is read when its page opens |
| `src/app/rowmenu.rs` | The right-click menu on list rows |
| `src/app/why.rs` | The panel below a red state in a list: the verdict, the likeliest causes and the last lines of the run that crashed |
| `src/app/side.rs` | The order of the sidebar, and Settings > Sidebar |
| `src/app/network.rs` | Network: the one sidebar entry and the tabs at the top (Health = the Network Lab, Ways in = Gateways, Load balancer addresses = MetalLB, Can A reach B); `View::NetLab`, `View::NetReach` and the two operator pages stay as they are and map to their tab (`tab_of`); the Settings rows under it |
| `src/app/netlab.rs`, `nettest.rs`, `netpath.rs` | Network Lab (the Health tab): the page with the overview, tests from this computer, the path as it should be |
| `src/app/nettry.rs` | Network Lab: tests from inside a pod, the matrix, the list of what was run |
| `src/app/ovntrace.rs` | Network Lab: the path as OVN computes it |
| `src/app/packets.rs` | Network Lab: the packet decoder, capture files, what went wrong in them, capturing (see `THIRD-PARTY.md`) |
| `src/app/nethelp.rs` | Network Lab: helpers, their images, limits and settings |
| `src/app/aside.rs` | the tick box of a cluster row in the sidebar: putting an open cluster aside and taking it back |
| `src/app/aifacts.rs` | AI: the facts, the filter for secrets, stand-ins for names |
| `src/app/aiharness.rs` | AI: finding, starting and ending Claude Code and Codex |
| `src/app/ai.rs`, `aichat.rs` | AI: routing, asking, settings; the panel |
| `src/app/aipage.rs` | AI: the facts of the page that's open |
| `src/app/aitools.rs` | AI: look-ups, what's allowed and how they're run |
| `src/app/openshift.rs`, `oscatalog.rs` | OpenShift, and its catalog |
| `src/app/proxmox.rs` | Proxmox |
| `src/app/companion.rs` | The Ai-health-agent: what becomes a case, AI investigating it, and the hooks that log and report it |
| `src/app/swipe.rs` | Back and forward with two fingers on a Mac's trackpad |
| `src/app/resize.rs` | More room for a volume claim: checking the typed size, the suggestions, kubectl's arguments |
| `src/app/nsfind.rs` | A superpower page opened in a namespace without its things: picks the namespaces that have them, and puts the choice back on leaving |
| `src/app/agentpage.rs` | The Ai Agent tab of the Incident Room: its heading, the row per cluster (with its name in reports), the tabs Cases and What it did |
| `src/app/report.rs` | Reporting: what a channel is, when a case is reported, the message, the hour's limit, the keychain entries of channels, and `report_send`, the only thing that sends |
| `src/app/channels.rs` | The shape of a message per kind of channel (Slack, Mattermost, Webhook, Email, Teams, Telegram, Discord, Signal, WhatsApp) and posting it |
| `src/app/chanform.rs` | The Ai Agent's Channels tab: the list, the form per kind, Try, the look at the message before the first save |
| `src/app/backup.rs` | Settings as a file: export (channels without secrets or who gets them) and import |
| `src/app/scaling.rs` | Autoscaling: HPAs and KEDA per workload in words (Triggers column, KEDA's detail lines); node pools against their ceiling (the cluster autoscaler's status config map, Karpenter NodePools); the tab strip. The KEDA tab (`keda_tab`: its pods, trigger authentications) is in `opinfra.rs`; `powers::TAB_OF` says `keda` is a tab of `autoscaling`, and `keda_alias` turns the old `View::Op(keda)` into that tab |
| `src/app/releases.rs` | Releases: per workload its image, when it rolled out, what manages it, its Git commit (a link opened only on a click) |
| `src/app/workload.rs` | References (uses / used by) and deployment Revisions |
| `src/app/search.rs` | The ⌘K search box |
| `src/app/ingress.rs` | Ingresses: what answers behind each, the check of its addresses from this computer, the By host view |
| `src/app/netpol.rs` | Network policies of a namespace read together: the grid of who may talk to whom, and what to look at |
| `src/app/netmap.rs` | Service Map, ingress TLS certificate check |
| `src/app/certs.rs` | Certificates: a small DER/X.509 reader, and how a secret shows them |
| `src/app/storage.rs` | Storage usage per volume claim (kubelet stats), and the loose ends: claims without a volume, volumes without a claim |
| `src/cloudauth.rs` | Signing in to AWS and Google Cloud without their programs: AWS's signing, tokens for EKS and GKE, profiles, the browser sign-in, the clusters' list, the kubeconfig file Kubedog writes, and `kubedog --cluster-token` (what kubectl starts for a token). No drawing; every request through `Ask`, only to the clouds' own hosts (`host_ok`) |
| `src/app/cloud.rs` | Settings > Clusters > Clusters on AWS and Google Cloud: the card, its threads, the settings' list of cloud clusters |
| `src/app/doctor.rs` | Settings > Doctor: the check of Kubedog's own setup (`Facts` in, `checks` out; nothing of it is a fact for an AI) |
| `src/app/feed.rs` | What changed: the bell at the top and its list |
| `src/app/terminal.rs` | Built-in terminal (portable-pty + vt100) and external terminal apps |
| `src/kube.rs` | Running `kubectl`/`helm` in the background, kubeconfig lookup, time helpers |
| `src/resources.rs` | Resource kinds, sidebar groups, table columns and cells, quantities |
| `src/logparse.rs` | Log level detection |
| `src/cron.rs` | A CronJob's schedule read: when it was last due, and how its last run went |
| `src/theme.rs` | Themes (backgrounds), accent colours, text sizes |
| `src/menu.rs` | macOS menu bar |
| `src/logo.rs` | The logo inside the program (window and Dock icon, start page, About) |
| `assets/fonts/` | The fonts that can be chosen, each with its licence (SIL Open Font License) |
| `assets/icons/` | The icon set: PNGs, `kubedog-macos.icns` and `kubedog-windows.ico` for release builds |

## Testing without clicking

`kubedog --screenshot out.png` draws the window off to the side, saves a picture and quits. It only
reads from clusters and never saves settings. Environment variables choose what to show:

- `KUBEDOG_SHOT_PAGE=pods|deployments|nodes|node|detail|logs|yaml|settings|...`
- `KUBEDOG_SHOT_CTXS=all|name,name` opens several clusters; `KUBEDOG_SHOT_ASIDE=name,name` puts some of them aside (tick box off in the sidebar)
- `KUBEDOG_SHOT_NS`, `KUBEDOG_SHOT_OBJ`, `KUBEDOG_SHOT_THEME`, `KUBEDOG_SHOT_ACCENT`, `KUBEDOG_SHOT_SYSTEM=light|dark`, `KUBEDOG_SHOT_SIZE=WxH`
- `KUBEDOG_SHOT_UPGRADE=1` (Readiness > Upgrade as if "Check for old APIs in use" and "Look at TLS secrets too" were pressed; reads only), `KUBEDOG_SHOT_ALERTS=1` (Monitoring > Alerts as if "Ask it" were pressed)
- `KUBEDOG_SHOT_PREFS=<json>` (sample settings, kept in memory only)
- `KUBEDOG_SHOT_TERMS=n` (n made-up sessions in the terminal at the bottom; `KUBEDOG_SHOT_TERMSIDE=1` shows them side by side)
- `KUBEDOG_SHOT_DEMO=1` (the sample cluster: with `KUBEDOG_KUBECTL=/nonexistent` nothing of your own is read)
- `KUBEDOG_SHOT_MOUSE="click 900,20; drag 910,300 910,120; hold 1,1 2,2; wheel 800,500 900; swipe 800,500 150"` (a scripted mouse, in points; a wheel step scrolls, more than 0 goes up; a swipe to the right goes back, `swiping` doesn't let go)
- `KUBEDOG_SHOT_PAGE=crd|crdobj` with `KUBEDOG_SHOT_CRD=plural.group`; `KUBEDOG_SHOT_SEARCH=text`;
  `KUBEDOG_SHOT_NS=a,b`; `KUBEDOG_SHOT_NSMENU=1`; `KUBEDOG_SHOT_FOLD=api.group,...`;
  `KUBEDOG_SHOT_PAGE=deploy` with `KUBEDOG_SHOT_TAB=revisions`

- `KUBEDOG_SHOT_PAGE=escluster|pucluster` with `KUBEDOG_SHOT_OBJ`, `KUBEDOG_SHOT_NS`, and `KUBEDOG_SHOT_LOGIN=1` to log in (reads only)
- `KUBEDOG_SHOT_PAGE=dex`, or `dexpage` with `KUBEDOG_SHOT_NS`, `KUBEDOG_SHOT_OBJ` (the workload's name), `KUBEDOG_SHOT_LOGIN=1` and `KUBEDOG_SHOT_DEX=answers.json` (made-up; `{"servers": {"<ns>/<workload>": {"config": "<made-up config text>", "trail": [answer, ...]}}}`; a config there stands for a click on a Secret; a picture never opens a port forward or reads a log for it)
- `KUBEDOG_SHOT_PAGE=vllm`, or `vllmmodel` with `KUBEDOG_SHOT_NS`, `KUBEDOG_SHOT_OBJ` (the workload's name), `KUBEDOG_SHOT_LOGIN=1` and `KUBEDOG_SHOT_VLLM=answers.json` (made-up answers; a picture never opens a port forward or reads a log for it; the file is one answer, or `{"servers": {"<workload name>": {"trail": [answer, ...]}}}` with the readings of each server oldest first, for the charts; the front page shows every server in the file)
- `KUBEDOG_SHOT_PAGE=op:indentiadb`, or `idbmodel` with `KUBEDOG_SHOT_NS`, `KUBEDOG_SHOT_OBJ` (the workload's name), `KUBEDOG_SHOT_LOGIN=1` and `KUBEDOG_SHOT_IDB=answers.json` (made-up: `{"<workload>": answer}`; nothing is asked of a pod)
- `KUBEDOG_SHOT_PAGE=op:redis`, or `redismodel` with `KUBEDOG_SHOT_NS`, `KUBEDOG_SHOT_OBJ` (the instance's name), `KUBEDOG_SHOT_LOGIN=1` and `KUBEDOG_SHOT_REDIS=answers.json` (made-up answers from the exporter: one answer, or `{"servers": {"<instance>": {"trail": [answer, ...]}}}`, oldest first; nothing is asked of a pod)
- `KUBEDOG_SHOT_PAGE=security` (Findings), `access`, `aqua` (Images, below) or `op:policies`: the tabs of Security; `security` takes `KUBEDOG_SHOT_FIX=1` to open every "How to fix"
- `KUBEDOG_SHOT_PAGE=monitoring` with `KUBEDOG_SHOT_TAB=alerts|prometheus|nodes` (or 0..2) shows one tab of Monitoring; `observatory` is the Nodes tab (with `KUBEDOG_SHOT_GRAFANA=answers.json`, made-up answers, nothing is asked) and `op:prom` the Alerts tab
- `KUBEDOG_SHOT_PAGE=aqua` with `KUBEDOG_SHOT_AQUA=answers.json` (made-up answers: `registries`, `images` by image reference, `vulns` by image reference; nothing is asked) and an Aqua console in `KUBEDOG_SHOT_PREFS` (`{"aqua":{"<context>":{"url":"https://aqua.example.com","user":"viewer"}}}`); `aquaimage` with `KUBEDOG_SHOT_OBJ=<image>` opens that image's vulnerabilities; `KUBEDOG_SHOT_SETTINGS=special` with `KUBEDOG_SHOT_AQUA_FORM=1` opens its form in Settings
- `KUBEDOG_SHOT_PAGE=proxmox` with `KUBEDOG_SHOT_PROXMOX=answers.json` (made-up answers, nothing is asked)
- `KUBEDOG_SHOT_PICK=name,name` or `failed` ticks rows; `KUBEDOG_SHOT_UNLOCK=1` shows confirmations (nothing is ever run); `KUBEDOG_SHOT_SCALEMANY=1` opens Scale for all ticked
- Clusters start with changes allowed in pictures too (as Settings says; nothing is ever run); `KUBEDOG_SHOT_LOCK=1`
  protects them, to see the lock closed; `KUBEDOG_SHOT_PROTECTED=1` also shows what a change in a protected cluster says
- `KUBEDOG_SHOT_LIVE=1` reads lists the way the app does outside pictures (`get --raw`, then a watch: the stand-in
  kubectl has to answer those; `KUBEDOG_SHOT_LIVE_SECS=2` makes a watch last that many seconds instead of 60), `KUBEDOG_SHOT_AT=3000` takes the picture that many milliseconds after the first frame
  whether something is still loading or not (a list while it arrives, a list after a watch brought changes), and
  `KUBEDOG_SHOT_KEPT=1` keeps and shows the rows of last time, in the folder `HOME` points at. `KUBEDOG_SHOT_CLOUD=aws` (or `aws-browser`, `google`) opens the cloud card in Settings > Clusters with made-up clusters (nothing is read or asked in a picture). `KUBEDOG_SHOT_DOCTOR=1` fills Settings > Doctor with made-up findings (nothing is checked in a picture). `KUBEDOG_SHOT_WINDOWS=1` shows what Settings > General shows on Windows only. `KUBEDOG_SHOT_SPEED=1` shows made-up numbers under "Where the time goes" in Settings > Doctor (nothing is measured in a picture). Without
  `KUBEDOG_SHOT_LIVE` a picture reads lists the old way (`get <kind> -o json`), starts no watch and keeps nothing.
- `KUBEDOG_SHOT_LOGFIELDS=1` switches Fields on in the logs; `KUBEDOG_SHOT_LOGMARKS=3,7` marks those lines (counted from 0,
  in every log shown) and `KUBEDOG_SHOT_LOGOPEN=4` opens that line to all its fields
- `KUBEDOG_SHOT_LOGFILTER=text` fills the logs' filter box (on `KUBEDOG_SHOT_PAGE=logs` and the pods side by side), `KUBEDOG_SHOT_LOGMARK=1` ticks "Highlight only", and `KUBEDOG_SHOT_LOGGO="back back"` (or `on`) goes to the line with the text before (or the next), once per word; `KUBEDOG_SHOT_LOGSOURCE=0` hides the `[pod/name/container]` in front of the lines
- `KUBEDOG_SHOT_LOGDOWNLOAD=1` draws the Download menu of the logs open (on `KUBEDOG_SHOT_PAGE=logs` and the pods side by side); a click on it writes nothing in a picture
- `KUBEDOG_SHOT_PAGE=pods` with `KUBEDOG_SHOT_PICK=name,name,...` and `KUBEDOG_SHOT_SPLIT=logs|merged|full|shells|leave`:
  the logs of those pods side by side, merged, the first one full size, made-up shell screens (with `KUBEDOG_SHOT_FOCUS=1`
  the second has the keyboard; no shell is started), or the question on leaving them
- `KUBEDOG_SHOT_PAGE=shell` with `KUBEDOG_SHOT_SHELL=1` shows a made-up screen; no shell is started in a screenshot; `KUBEDOG_SHOT_WSL=Ubuntu,Debian` makes up WSL Linuxes
- `KUBEDOG_SHOT_PAGE=netlab` (the Health tab) with `KUBEDOG_SHOT_TAB=0..3` (overview, from this computer, from a pod, packets); `KUBEDOG_SHOT_PAGE=netreach` is the Can A reach B tab (`KUBEDOG_SHOT_OBJ="shop/web>shop/api>8080"`), `op:gateways` the Ways in tab, `op:metallb` the Load balancer addresses tab; and `KUBEDOG_SHOT_NETTEST=results.json` (made-up results, nothing is tested), `KUBEDOG_SHOT_NETTRY=results.json` (made-up tests from pods), `KUBEDOG_SHOT_TRACE=answer.txt`, `KUBEDOG_SHOT_PCAP=file.pcap`
- `KUBEDOG_SHOT_PAGE=hive`, with `KUBEDOG_SHOT_RIGHTS=1` to ask what the account may do
- `KUBEDOG_SHOT_PAGE=detail` with `KUBEDOG_SHOT_TAB=containers|environment|network|scheduling|storage|files|whatif`; commands in a
  container only run with `KUBEDOG_SHOT_EXEC=1` (`KUBEDOG_SHOT_FILES=container`, `_PATH`, `_FILE`, `_DF=container`)
- `KUBEDOG_SHOT_RELOGIN=oc` (or `none`: no oc on the computer) shows the card of a login that has ended, with a made-up OpenShift address; oc is never started in a screenshot
- `KUBEDOG_SHOT_UPDATE=9.9.9` makes up a newer version for the top bar and Settings > About; GitHub is never asked in a screenshot
- `KUBEDOG_SHOT_BREW=1|ready|running|done|failed|moved|half|behind|stayed|kept|gone` (with `KUBEDOG_SHOT_UPDATE`) shows the Homebrew update in the top bar and Settings > About (`ready`: downloaded, with "Restart to update"; `move`, without `KUBEDOG_SHOT_UPDATE`: the move to the new tap is offered); Homebrew is never started in a screenshot
- `KUBEDOG_SHOT_START=settings` shows Settings as opened from the start page
- `KUBEDOG_SHOT_AI_OPEN=litellm` (or another provider) shows that provider's settings open in Settings > AI
- `KUBEDOG_SHOT_AIRGAPPED=on|auto|forced` shows Settings > About as air-gapped: by hand, by itself, or by the installation;
  with `auto` and channels that are on, of other kinds than Slack, Mattermost and Email, the top bar also says how many
  are paused
- `KUBEDOG_SHOT_PAGE=needs` shows the Incident Room's Needs a look tab (it waits for the probe and for the lists of the superpowers found)
- `KUBEDOG_SHOT_PAGE=incident` with `KUBEDOG_SHOT_TAB=0..5` shows the Incident Room's own tabs (What changed ... Drift from Git; a bigger number shows the last); `KUBEDOG_SHOT_PAGE=agent` its Ai Agent tab (below). The strip on top holds every tab that isn't Off: `KUBEDOG_SHOT_PREFS='{"powers":{"needs":"off"}}'` leaves Needs a look out
- `KUBEDOG_SHOT_PAGE=op:<id>` shows an operator's page by its id in `powers.rs` (`op:flux`, `op:flagger`, `op:argo`; with `op:argo`, `KUBEDOG_SHOT_OBJ=<app or ApplicationSet>` opens its page, and `KUBEDOG_SHOT_ARGO="group=project|destination|set,health=Degraded,sync=OutOfSync,pick=<group>,all=1"` sets how the front page is grouped, filtered and opened)
- `KUBEDOG_SHOT_PAGE=releases` shows the Releases page
- `KUBEDOG_SHOT_PAGE=readiness` with `KUBEDOG_SHOT_TAB=0..4` (before the tabs for access and security moved to Security it was 0..6; 3 is Efficiency: with a Grafana in `KUBEDOG_SHOT_PREFS` and `KUBEDOG_SHOT_GRAFANA=answers.json`, its `day` part holds made-up answers for the past day (`cpu`, `mem`, `first`); 4 is Old config; it waits for the config maps' times)
- `KUBEDOG_SHOT_PAGE=autoscaling` shows the Autoscaling page (it waits for the HPAs, KEDA's and Karpenter's lists and the cluster autoscaler's status); add `KUBEDOG_SHOT_TAB=keda` for the KEDA tab (`KUBEDOG_SHOT_PAGE=keda` or `op:keda` opens it too)
- `KUBEDOG_SHOT_PAGE=forwards` shows the Port forwards page with two made-up forwards (none is started)
- `KUBEDOG_SHOT_PAGE=list:<Kind>` (as the code names it: `list:CronJobs`, `list:PersistentVolumes`) shows the list of any kind
- `KUBEDOG_SHOT_PAGE=agent` with `KUBEDOG_SHOT_TAB=cases|did|channels|work` (or 0, 1, 2, 3) shows the Ai Agent page;
  `KUBEDOG_SHOT_CASES=1` makes up four cases (and lines for What it did) in the first open cluster, on any page;
  `KUBEDOG_SHOT_CHANNELS=1` makes up five channels (never saved, no keychain); with `KUBEDOG_SHOT_AIRGAPPED=on` only
  Slack, Mattermost and Email can be added (in a picture `airgapped()` follows `KUBEDOG_SHOT_AIRGAPPED`). The made-up
  Signal channel is off; the made-up Teams channel is on, so with Air-gapped on (or `auto`) it shows as paused, in its
  row, the heading and the top bar (without `KUBEDOG_SHOT_CASES`: with it, the two channels of the made-up cases
  come first and these aren't made up). The made-up cases are never solved by what the stand-in lists;
  `KUBEDOG_SHOT_CHANFORM=<kind>|edit|look` opens the form. Nothing is ever sent and no keychain is read in a screenshot. In unit tests `report_send` hands
  what it would send to `Reports::fake` (a test without one fails there), and the keychain helpers of report.rs
  refuse, so no test reaches the keychain or the network
- `KUBEDOG_SHOT_ZOOM=0.6` (see more of a long page), `KUBEDOG_SHOT_SCROLL=600`, `KUBEDOG_SHOT_THRESHOLD=50`,
  `KUBEDOG_SHOT_HSCROLL=<points>` (a list scrolled sideways)
- `KUBEDOG_SHOT_SETTINGS=<section>` opens that section of Settings (its name, or how it starts: `ai`, `clusters`);
  `KUBEDOG_SHOT_SETUP=1` (or `netlab`) opens the setup of Proxmox (or the Network Lab) in Settings > Superpowers
- `KUBEDOG_SHOT_FILTER=text` types in a list's filter (`key:value` words become chips; with `KUBEDOG_SHOT_FILTERFOCUS=1`
  what's offered for the last word is shown, as if the box had the keyboard); `KUBEDOG_SHOT_PICKER=1` shows the column menu open;
  `KUBEDOG_SHOT_HISTORY=1` makes up a node's readings for its chart; `KUBEDOG_SHOT_READINGS=<n>` waits for that many
  Postgres readings before the picture
- `KUBEDOG_SHOT_EDIT=1` opens a config map's data for editing (nothing is saved); `KUBEDOG_SHOT_REVEAL=1` shows the
  first value of the opened object's data; `KUBEDOG_SHOT_SINCE=1h` (or another choice of the logs' menu) sets how
  far back logs go
- `KUBEDOG_SHOT_NAMES=1` asks for short names of long cluster names, as when they're opened; `KUBEDOG_SHOT_RESUME=1`
  starts from the clusters chosen last time (a picture otherwise starts with none)
- `KUBEDOG_SHOT_RESIZE=1` opens the Resize dialog on a volume claim's page (`KUBEDOG_SHOT_PAGE=obj:PersistentVolumeClaims`); a dialog needs a few more frames, e.g. `KUBEDOG_SHOT_MOUSE="hold 5,5 6,6; hold 7,7 8,8"`
- `KUBEDOG_SHOT_TYPED=text` puts text in the AI chat's box (with `KUBEDOG_SHOT_AI=chat`); on `KUBEDOG_SHOT_PAGE=agent` it goes in the question box of the page, and `KUBEDOG_SHOT_AI=1` with `KUBEDOG_SHOT_PREFS='{"ai":{"on":true}}'` shows a made-up AI and model in it
- `KUBEDOG_SHOT_MENU=1` builds the macOS menu bar in a picture too, and prints what was built;
  `KUBEDOG_SHOT_TIMING=1` prints how long a list page takes to lay out per frame

- `KUBEDOG_SHOT_FEED=1` opens the list under the bell with made-up lines (a window needs a few more frames: `KUBEDOG_SHOT_MOUSE="hold 5,5 6,6; hold 7,7 8,8"`)
- `KUBEDOG_SHOT_AI=waits-look` (or `waits-yes`) shows the line at the top of the window for a hidden chat that waits for a yes
- `KUBEDOG_SHOT_AI=1` (or `confirm`, `look`, or `chat` for the chat about a page) shows the AI panel with a made-up answer (on a workload's page, `KUBEDOG_SHOT_PAGE=deploy`, with proposal buttons); nothing is ever asked in a screenshot

The full list is in `maybe_screenshot` in `src/app.rs`.

## Trying a channel without sending anywhere

Tests and pictures never send a message to a real service (a test that posts uses a listener on 127.0.0.1). To try **Try it with a made-up problem** in the app, give a channel an
address on this computer instead of a real service. Plain `http://` is only accepted for 127.0.0.1, so a small
listener that prints what it gets is enough:

```sh
python3 -c '
from http.server import BaseHTTPRequestHandler, HTTPServer
class H(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        print(self.path, body.decode(errors="replace"), flush=True)
        self.send_response(200); self.end_headers(); self.wfile.write(b"ok")
HTTPServer(("127.0.0.1", 8099), H).serve_forever()'
```

Then add a **Mattermost** or **Webhook** channel with the address `http://127.0.0.1:8099/hooks/try` (a **Signal**
channel takes `http://127.0.0.1:8099` as its bridge and posts to `/v2/send`), and click Try: the listener prints
the JSON. Answer with another status (`self.send_response(429)` with a `Retry-After` header, or 500) to see what
Kubedog says when a channel refuses. Slack, Discord, Teams, Telegram and WhatsApp only take their own hosts, so
they can't be pointed at a listener: only their unit tests cover them. Email needs a mail server with TLS. The
address goes into the system's keychain, under `report-<id>@<host>`, like a real one.
This uses no cluster: the made-up problem is about deployment web in shop.

## Local helper image

Run `scripts/helper-image.sh linux/arm64` or `scripts/helper-image.sh linux/amd64` from the checkout.
The script takes the package version from Cargo.toml, adds the architecture to the local tag and checks the tools
with no network, a read-only filesystem and all capabilities dropped. It does not publish an image.
The base image digest is pinned. Alpine package versions are resolved when building and listed in
`/etc/kubedog-packages` inside the resulting image.

For the opt-in DNS integration test, use only a newly created disposable kind cluster named `kubedog-netlab`.
Give it a separate temporary kubeconfig outside the regular kubeconfig directory. Set both `KUBECONFIG` and
`KUBEDOG_KIND` to that file and `KUBEDOG_IMAGE` to the local image tag. Before each change verify that the
context is `kind-kubedog-netlab` and the API server is on 127.0.0.1. Load the local image into that cluster
with `kind load docker-image "$KUBEDOG_IMAGE" --name kubedog-netlab`. Run
`cargo test --locked dns_in_disposable_kind -- --ignored`. Check for leftover pods with the
`kubedog-helper` label and delete only the disposable cluster you created. Never point these tests at a user cluster.


### Packaging the helper

Start Docker with Buildx and install `crane` and `jq`. Run `scripts/release.sh --build-only` for local checks and packaging. This builds Linux amd64 and arm64 images, checks each under two user IDs and saves Docker archives in `target/dist`. The local tags are `kubedog-helper:<version>-amd64` and `kubedog-helper:<version>-arm64`. Both files are covered by SHA256SUMS. For just one archive pass an output directory as the second argument of `scripts/helper-image.sh`.

For publication the release owner must first sign Docker into GHCR with permission to write packages. Only the release script publishes, after the version confirmation. It checks for an existing version, uploads both tested archives by digest, creates one multi-platform tag, checks its manifest and records the digest in the release notes. Both archives are release assets. If anonymous access fails, verify package visibility before advertising the image. Never replace a published tag. A local image build does not change the default image in the app.

Run the additional ignored helper tests only with the disposable cluster described above. The file test expects a pod named `sample` running the helper as UID 65532, a container named `sample` and its pod UID in `KUBEDOG_SAMPLE_UID`. The volume test expects an unused bound scratch claim named `sample-data` and its UID in `KUBEDOG_CLAIM_UID`. The packet test accepts `KUBEDOG_CAPTURE_POD` to use in-pod capture instead of a privileged node helper.
