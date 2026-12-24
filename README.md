# Kubedog

<img src="assets/icons/kubedog-128.png" alt="" width="96" align="right">

A fast desktop app for Kubernetes clusters, for macOS, Windows and Linux. It talks to clusters through your own
`kubectl`, so it works with whatever your kubeconfig can reach, and it never changes a cluster without asking.

A short tour with pictures and tips: [pezzking.github.io/kubedog](https://pezzking.github.io/kubedog/).

![Workloads at a glance: what runs, what fails and why](docs/images/workloads.png)

New installs start with Dark, Blue and Inter at size 16. Change them in **Settings → General**.

Superpowers can also show pod readiness for Vault, OpenBao, inference servers, data stores, Rancher and other services. Operator pages include KServe, KubeRay, CSI snapshots and Argo Rollouts. See the [coverage list](docs/FEATURES.md#component-and-operator-inventories).

If Rancher is missing, open the cluster and go to **Settings → Rancher**. Enter the HTTPS server address and connect with a local account or a Rancher bearer token. Kubedog remembers the address for that cluster and keeps credentials in memory only.

Superpowers can connect a failing mount to its storage claim, show Vault leader labels and distinguish a waiting inference workload from a failed model. **Settings → Helpers** controls temporary diagnostic pods. New installations start with helpers off. By default, Kubernetes uses the matching Kubedog helper image and OpenShift uses its own tools. Enable them per cluster for a DNS test, a short-lived tools shell, read-only usage checks on unused claims, or a file browser for containers without `ls`. DNS tests and tools shells follow the selected namespace. You can set a fallback per cluster. Pod capture uses only `NET_RAW` by default. See [helper permissions and offline setup](docs/FEATURES.md#helpers-timings-and-sign-in).

The GPU page lists device allocations. Data stores shows replica and backup evidence, while Registry & delivery links failed pulls to matching Harbor routes. AWS profiles can use [web identity](docs/FEATURES.md#additional-evidence-on-component-pages).

## Why Kubedog

- **See what's wrong first.** Every page starts with what is, then why, then what to do: "2 workloads failing", "No
  node found for it yet".
- **Every change asks first.** Nothing is scaled, deleted or restarted until you confirm, and the confirmation says
  what will happen and which cluster it acts on. A cluster can be protected (its lock, or Settings > Clusters): then
  it refuses changes until you allow them.
- **Several clusters side by side**, each with its own colour in every list, in one table with a count per cluster. A tick box on each cluster in the sidebar puts one aside (nothing of it is read or shown, its row stays greyed) and takes it back, without going back to the start page.
- **Up to four pods side by side:** tick 2 or more pods (the last 4 ticked are taken) for their logs on one page (one set of controls, scrolling
  together by time, or merged into one list), or a shell in each. Every shell has its own input: what you type goes
  only to the one you clicked.
- **Superpowers:** pages that answer a question (what changed, is the network well, can this be upgraded), and pages
  for what runs in a cluster, such as Argo CD, OpenShift and Postgres. See [below](#superpowers).
- **Security, one place:** **Findings** (accounts that may do anything, pods with strong rights on their node,
  namespaces without a Pod Security level or a deny-all network policy, ingresses without TLS and more, the riskiest
  namespace first, each with how to fix it as text to copy), **Access** (who may do what), **Images** (Aqua) and
  **Policies** (Kyverno, Gatekeeper) when you have them. It only reads.
- **Logs you can search:** the text you look for is marked, with every other line hidden or kept (Highlight only),
  and ↑ ↓ go from one match to the next. Use **Display** for timestamps, JSON fields and text size. Use **Warnings+** to see warnings and errors, or Shift-click a level to see just that level.
  Logs is a tab right after Overview, and **Download** saves what's shown, only the lines that match, or a fresh read
  from the cluster (the last 100 lines up to everything) as a file in Downloads.
- **Filter with chips:** type `namespace:shop status:crash restarts:>3 label:app=web` in a list's filter and each
  becomes a chip, with namespaces, nodes, statuses and labels offered as you type.
- **Copy any address:** a small copy icon sits next to every address Kubedog shows (ingress hosts, port forwards, Grafana, runbooks and more), and the address stays a link that opens in your browser; a service's page lists its endpoints, one per port, each with its own icon.
- **Lists that keep up by themselves:** a page's lists are read once and then follow the cluster's changes, and
  rows show while a big list is still arriving.
- **Works without internet.** Nothing is downloaded after installing and there are no statistics. At every start and every four hours it asks github.com for the newest version number; it stops by itself where there's no internet, and an Air-gapped switch makes it never ask (and keeps the Ai Agent to Slack, Mattermost and Email).
- **Works with a limited account.** Kubedog asks a cluster once whether you may read all namespaces. If not, it
  reads only the namespaces you list for that cluster (or the one of its context) and never asks for all of them.
- **AI help only if you want it.** It's off until you switch it on, and you decide what may be sent and where. It may
  propose a restart or a scale as a button; a click only opens the usual question, and nothing changes before you
  confirm it there.
- **An Ai Agent that can tell your team.** Switched on per cluster, it watches while Kubedog is open and opens a case
  for what stays broken, on a tab of the Incident Room (Ai Agent, under Superpowers). If you add a channel (Slack,
  Mattermost, Email, Microsoft Teams, Telegram, Discord, Signal, WhatsApp or a plain webhook), it sends a few
  lines there: which cluster, what's broken and Kubedog's likely cause. Never logs, values or secrets. Per channel you
  choose what counts (critical only, critical and availability, or everything) and which namespaces and names. With AI on,
  a box at the bottom of its page takes questions about the cases ("what broke overnight?").

Everything it does is in [docs/FEATURES.md](docs/FEATURES.md).

## A look around

| | |
|---|---|
| ![The list of pods](docs/images/pods.png) Lists of every kind, with filters, columns you choose and actions on each row. | ![A pod's page](docs/images/pod.png) A pod's page: whether it's well, what it talks to, and how it came up. |

## Superpowers

Pages that answer a question instead of listing objects. They have their own section in the sidebar, and each can
be set to Auto, On or Off in Settings; Off reads nothing for it.

**Needs a look** is the first tab of the Incident Room: one list, worst first, of what needs a person across every superpower found in your
clusters (an Argo CD app that is degraded, a certificate that expired, a backup that failed, a Postgres cluster that isn't
healthy, a model server that is broken, a node that is down), each with why in plain words and what to do; a click opens it
where it is looked after. It also lists what is red now in nodes, workloads and claims, with the likely cause. The Incident
Room is one entry under Superpowers with tabs: Needs a look, Ai Agent, What changed, Why is it broken, Errors in logs, Can A reach B,
Compare clusters, Drift from Git. Each tab keeps its own switch in Settings > Superpowers (Auto, On or Off).

| | |
|---|---|
| ![Incident Room](docs/images/incident.png) **Incident Room:** what needs a look, its Ai Agent that watches and reports, what changed, why it's broken, errors in logs, can A reach B, comparing clusters and drift from Git, as tabs of one page. | ![Pod Hive](docs/images/hive.png) **Pod Hive:** a honeycomb of pods, filled as far as each uses its memory or CPU limit, with what's close to the edge and what asks for far more than it uses. |
| ![Readiness](docs/images/readiness.png) **Readiness:** before an upgrade or a drain: one "ready to upgrade?" answer (old APIs, budgets that hold up a drain, nodes that can't be lost, certificates near the end, each with what to do), what stands in the way, whether the cluster can lose a node, pods running old config, what expires, what's used, reserved and wasted (with requests suggested from a day of Prometheus history). | ![Network Lab](docs/images/netlab.png) **Network:** one page with tabs: *Health* (is the network well, from what the cluster says itself, with tests from this computer or from a pod, and a look at packets), *Ways in* (ingresses, routes and gateways), *Load balancer addresses* (MetalLB) and *Can A reach B*. A tab shows only when its source is found. |

![Shell](docs/images/shell.png)

The built-in terminal opens at 40% of the window height. Drag its top edge to resize it.

**Shell:** full-size terminals, each set up for one cluster, with ready commands for the tools you have. On a
protected cluster, zsh and bash ask before a command that changes something.

**Superpowers → Overview** groups the tools available in your clusters. Star pages for quick access or use search to reach a collapsed group. Kubedog remembers favourites, open groups, page and namespace choices separately for each cluster and combination of clusters.

**Diagnostics** show what controllers report, including rejected inference routes, queued workloads, failed rollout checks and disconnected Rancher agents. Component pages connect pod failures to recent warnings and show whether matching Services have ready endpoints.

Found by themselves when a cluster has them:

- **Argo CD** (what needs a look and why, with what to do; the tree of what an app made and its pods; will it put a drift back by itself; apps of apps; ApplicationSets), **Flux** (where a deploy stopped, and what waits behind it), **Flagger** canaries (traffic moved, the check that failed) and Tekton
- **OpenShift:** updates, known risks and what's in the way; and when your login has ended, a Log in button that opens the sign-in in your browser (`oc login --web`)
- **S3 storage** brings MinIO and Silo together with pod status for Ceph RGW, SeaweedFS, RustFS, Garage, NooBaa, MinIO AIStor, Zenko CloudServer, VersityGW and Cloudian HyperStore.
- **Postgres** (CloudNativePG, with a "needs a look" list and a plain verdict on whether each cluster can be restored), **Elasticsearch** (ECK, with the operator's licence), **Pulsar**, **vLLM** (model servers as cards with live load and a plain-words verdict, GPUs, settings explained, why one doesn't start, KServe and inference pools) and **Dex** (login servers: a verdict, connectors, apps, signing keys and settings read without their secrets)
- External Secrets and Vault, **cert-manager** (why a certificate is stuck, from its request, order and challenge, with what to do, and what uses it), Kyverno and Gatekeeper, Crossplane
- Kafka (Strimzi), Redis (operators), MongoDB, RabbitMQ, Tekton, Keycloak, Longhorn, MetalLB: each object says why it isn't well, in plain words, with what to do and the pods behind it; the ones that need a look come first. Flux and External Secrets say it the same way
- Rook Ceph and Longhorn, Velero and Kasten backups (failed ones first with why, and disks nobody backs up in red), **Monitoring** (one page, three tabs: Prometheus' firing alerts by the workload they're about, with what to do; its servers, monitors and rules; and, with a Grafana set up, the nodes), GPUs, gateways and routes
- **Redis and Valkey** found by their pods, with or without an operator (a card for each: version, primary and replicas, memory against its limit, whether data is kept, whether a password is set, and what is wrong with what to do; how busy it is from its exporter, after you allow it)
- **Releases** (always there): per workload its image, when it rolled out, what manages it (and whether that is synced, out of sync or failing), what changed in the last day, and its Git commit
- **Autoscaling** (always there): per workload what its HPA or KEDA says in words (at its maximum, can't read its metric, scaled to zero), and how far each node pool can still grow (cluster autoscaler, Karpenter). With KEDA, a **KEDA** tab on the same page: KEDA's own pods and its trigger authentications (which are used, which are named and not there)
- **Proxmox** (optional): the hosts and virtual machines under the cluster
- **Aqua Security** (optional, per cluster; the Images tab of Security): per namespace the images its containers run, and what your own Aqua console found in each: critical, high, medium and low vulnerabilities, when it was scanned, or that it wasn't; a click lists them. Reads only

The pictures show a made-up cluster.

## Install

You need `kubectl` (or OpenShift's `oc`) on your `PATH`; the Windows installer brings one along.

### macOS (Apple silicon)

Download `kubedog-<version>-macos-arm64.dmg` from [Releases](https://github.com/pezzking/kubedog/releases), open it and drag Kubedog to
Applications. It's signed and checked by Apple (notarized), so it opens without a warning, also on a Mac without
internet.

Or, with Homebrew, the same app:

```sh
brew install --cask pezzking/tap/kubedog-app
```

To update: `brew upgrade --cask kubedog-app`.

### Linux

Download `kubedog-<version>-linux-amd64.tar.gz` (or `-arm64`) from [Releases](https://github.com/pezzking/kubedog/releases), then:

```sh
tar xzf kubedog-*-linux-*.tar.gz
sudo install kubedog-*/kubedog /usr/local/bin/
kubedog
```

It needs a desktop (X11 or Wayland) with OpenGL or Vulkan, and glibc 2.28 or newer (Debian 10, Ubuntu 18.10,
RHEL 8 and later).

### Windows

Download `kubedog-<version>-windows-setup.exe` from [Releases](https://github.com/pezzking/kubedog/releases) and run it. It's one file for every
64-bit Windows computer (Intel, AMD or ARM) and installs the program that fits. It installs for you alone, without an
administrator, and adds Kubedog to the Start menu; remove it again under Settings > Apps > Installed apps.

Windows may say the publisher is unknown: the program isn't signed yet. Choose "More info", then "Run anyway".

Kubedog reaches clusters through `kubectl`. The installer brings a recent one, and Kubedog uses that one even when
an older `kubectl` is on the computer (untick it while installing to have Kubedog use yours, or OpenShift's `oc`). It
also brings `helm` for the Helm page and the CloudNativePG plugin (`kubectl cnpg`) for the Postgres page, and uses
those too. Other tools, such as `argocd`, are yours to install; in a WSL Linux, all of them are.

Without installing: the `.zip` files hold the same `kubedog.exe`, without `kubectl`. Take `-x64` for Intel or
AMD (nearly every PC) and `-arm64` for an ARM computer such as a Snapdragon laptop; the wrong one gives "This app can't run on your PC".

### macOS, the program alone

`kubedog-<version>-macos-arm64.tar.gz` holds the program without the app around it, also signed and checked by
Apple:

```sh
tar xzf kubedog-*-macos-arm64.tar.gz
./kubedog-*/kubedog
```

Apple's answer can't be fixed to a program alone, so a Mac asks Apple the first time it's started. Without
internet, take the `.dmg`.

## First start

1. Open Kubedog. The start page lists every cluster from your kubeconfig files (`KUBEDOGCONFIG`, then `KUBECONFIG`,
   then `~/.kube/config`); more files can be added in the app.
2. Click a cluster to open it. Every change asks before it's done; to protect a cluster for the session, click the
   lock next to its name (or have it start protected in Settings > Clusters).

No `kubectl` on the computer? The first page says so and how to install it, and offers a made-up sample cluster to
look around in. Optional extras: `helm` for the Helm page, the `kubectl cnpg` plugin for live Postgres state, `curl`
for Elasticsearch and Pulsar.

Clusters on AWS (EKS) or Google Cloud (GKE)? **Settings > Clusters** signs in and lists them by name: no `aws`,
`gcloud` or helper program needed.

A bell at the top lists what changed while Kubedog was open (a new problem, an ended login, a cluster that
stopped answering, a newer version); a click goes there.

Something doesn't work? **Settings > Doctor** checks what Kubedog needs (kubectl, the kubeconfig files, the keychain,
a proxy, whether each open cluster answers and its login still holds) and says what to do about what isn't right.

## Without internet (air-gapped)

Nothing is downloaded while installing or afterwards, and Kubedog keeps no statistics. One thing is asked from the
internet without a click: at every start and every four hours, github.com is asked which Kubedog version is the newest, so it can tell you
when yours is old. Nothing about you, your computer or your clusters is sent, and nothing is installed by itself.
Its AI help is off until you switch it on, and can be pointed at a model inside your own network.

To make Kubedog never ask: switch on **Air-gapped** in Settings > About. Left alone, Kubedog does it itself: after
a look without an answer it waits a day, and after three of those it stops and switches Air-gapped on. To have it
on from the first start, tick **Air-gapped** in the Windows installer (or run it with `/AIRGAPPED`, and `/S` for no
questions), or start Kubedog with `KUBEDOG_AIRGAPPED=1` on any system. While Air-gapped is on, the Ai Agent only
sends to Slack, Mattermost and Email; channels of other kinds are kept but
paused, and the top bar says so when Kubedog switched it on by itself.

- **Windows:** carry `kubedog-<version>-windows-setup.exe` and `SHA256SUMS` inside. The installer
  holds everything, `kubectl` included, and needs no administrator. Tick **Air-gapped** while installing.
- **macOS:** carry the `.dmg` and `SHA256SUMS` inside. Apple's check travels inside it, so it opens without asking
  Apple. `kubectl` or `oc` has to be on the computer already.
- **Linux:** carry the `.tar.gz` and `SHA256SUMS` inside and install by hand as above. `kubectl` or `oc`
  has to be on the computer already.

Check the file after carrying it over, as below.

## Check a download

Every release has a `SHA256SUMS` file:

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

## How well each system is tried

| System | State |
|---|---|
| macOS, Apple silicon | Built and used daily |
| Linux, amd64 and arm64 | Built, and seen to start on Debian 11; its window hasn't been looked at yet. Some parts are still written for macOS (opening an outside terminal app, the file chooser) |
| Windows, amd64 and arm64 | Built, **not yet tried on a Windows computer**. Expect rough edges; the built-in shell and outside terminals are written for macOS |

## Where your settings are kept

One file, `prefs.json`, in `~/Library/Application Support/Kubedog` (macOS), `~/.config/kubedog` (Linux) or
`%APPDATA%\Kubedog` (Windows). Kubeconfigs added by pasting go into a `kubeconfigs` folder next to it, readable only
by you. Logins (Grafana, Aqua, Proxmox, Elasticsearch, AI keys) are kept in memory or the system's keychain, never in
that file. Your own kubeconfig files are only changed when you delete a context from the start page, after a
confirmation.

## Building it yourself

```sh
cargo run
```

More in [docs/DEVELOPING.md](docs/DEVELOPING.md): building, tests, where things are in the code, making a release.

## Licence

Apache License 2.0, see [LICENSE](LICENSE). Special thanks to the third-party components Kubedog is built with and
works with: see [THIRD-PARTY.md](THIRD-PARTY.md). Notices for the libraries come with every download.
