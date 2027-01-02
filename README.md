<img src="assets/icons/kubedog-128.png" alt="" width="84" align="right">

# Kubedog

**A desktop client for Kubernetes on macOS, Windows and Linux.** Find a failing workload, compare logs across pods and check what changed. Kubedog uses your kubeconfig and asks before applying changes to a cluster.

[**Download the latest release**](https://github.com/EagletLabs/kubedog/releases/latest) · [Website](https://kubedog.eaglet.nl/) · [Interactive tour](https://kubedog.eaglet.nl/#look) · [Install](#install) · [Air-gapped setup](#without-internet-air-gapped) · [All features](docs/FEATURES.md)

[![Kubedog showing a failing deployment and its recent warning in a sample cluster](docs/images/overview.png)](https://kubedog.eaglet.nl/#look)

## Install

Get the app and `SHA256SUMS` from [the latest release](https://github.com/EagletLabs/kubedog/releases/latest). For live clusters, put `kubectl` or OpenShift’s `oc` on your `PATH`. The Windows installer includes `kubectl`.

| Platform | Download | Installation |
|---|---|---|
| [macOS](#macos-apple-silicon) · Apple silicon | `macos-arm64.dmg` | Open the notarized disk image and drag Kubedog to Applications. |
| [Windows](#windows) · x64 or ARM64 | `windows-setup.exe` | Run the per-user installer. No administrator access needed. |
| [Linux](#linux) · AMD64 or ARM64 | `linux-amd64.tar.gz` or `linux-arm64.tar.gz` | Extract the archive and install the binary on your path. |

### macOS (Apple silicon)

With Homebrew, install the same app using this command.

```sh
brew install --cask eagletlabs/tap/kubedog-app
```

If Homebrew requests trust, review the [cask](https://github.com/EagletLabs/homebrew-tap/blob/main/Casks/kubedog-app.rb) and run `brew trust --cask eagletlabs/tap/kubedog-app` before retrying.

Already using `pezzking/tap`? Both taps receive the same releases. **Restart to update** in the top bar, or **Update with Homebrew** in Settings > About, moves Kubedog to `eagletlabs/tap` by itself; `brew upgrade --cask kubedog-app` in a terminal keeps it where it is. For an offline Mac, use the disk image.

<details>
<summary>Run the standalone macOS binary from Terminal</summary>

Download the signed `macos-arm64.tar.gz` archive. The first launch requires internet access for Apple’s verification.

```sh
tar xzf kubedog-*-macos-arm64.tar.gz
./kubedog-*/kubedog
```

</details>

### Windows

The installer selects the right architecture, adds a Start menu entry and bundles `kubectl`, Helm and the CloudNativePG plugin. Deselect the bundled tools to use your own. Install tools used inside WSL separately.

The Windows installer is unsigned. Windows may show an unknown publisher warning. [Check the download](#check-a-download) before running it.

For a portable copy, choose the Windows ZIP for x64 (Intel or AMD) or ARM64. The ZIP contains the executable without the bundled tools.

### Linux

Download one archive into an empty directory, then run the following commands there.

```sh
tar xzf kubedog-*-linux-*.tar.gz
sudo install kubedog-*/kubedog /usr/local/bin/
kubedog
```

Requires X11 or Wayland, OpenGL or Vulkan, and glibc 2.28 or newer.

## First start

The gear in the upper-right corner opens **Settings** from any view. Click it again to go back.

1. **Pick a cluster.** Kubedog reads `KUBEDOGCONFIG`, then `KUBECONFIG`, then `~/.kube/config`. Add more files from the start page or explore the sample cluster.
2. **Protect a cluster.** Click the lock next to a cluster to block changes for this session. Use **Settings → Clusters** to start protected or to sign in to AWS EKS or Google GKE.
3. **Open Workloads → Overview.** Select a failing workload, inspect recent warnings, then open a pod’s logs. Cluster → Overview also lets you choose namespaces and open Events from the warnings tile. Use **Settings → Doctor** if a cluster or login is unavailable.

For additional diagnostics, install `helm` for Helm, `kubectl cnpg` for live Postgres status and `curl` for Elasticsearch and Pulsar.

If Kubedog cannot find the ECK operator licence, enter its namespace under **Settings → Superpowers → Elasticsearch → Configure** and click **Save**. Use **Test connection** to check it again.

If Rancher is outside the cluster, enter the HTTPS address in **Settings → Superpowers → Rancher → Configure** for that cluster. Connect with a local account or a bearer token.

## Why Kubedog

- **Compare clusters.** Open several contexts together. Labels and colours identify each cluster. Hide one temporarily and keep the list filter and namespace choices for the others.
- **Trace a failure.** Incident Room brings together recent changes, log errors, network reachability and drift from Git.
- **Work with limited access.** Inspect the namespaces available to your account. Review the target cluster and resources before confirming a change.
- **Keep AI optional.** Choose a provider and decide what it can receive. Enable the AI Agent per cluster to watch for persistent failures while Kubedog is open. Configure reporting channels separately.

## A look around

| Inspect a pod | Follow its logs |
|---|---|
| [![Pod overview with container health and network connections](docs/images/detail.png)](docs/images/detail.png) | [![Pod log stream with level filters](docs/images/logs.png)](docs/images/logs.png) |
| Check resource usage, connections, files and environment variables. | Select up to four pods to scroll together or merge their logs by timestamp. |

| Task | Shortcut or action |
|---|---|
| Find a page or resource across open clusters | **Cmd+K** on Mac or **Ctrl+K** on Windows and Linux |
| Search the current pane | **Cmd+F** or **Ctrl+F**, then **Enter** or **Shift+Enter** to move between matches |
| Change the highlight style | Click the coloured dot in Find for four colours, a red outline or a purple underline |
| Search terminal scrollback | **Cmd+F** on Mac or **Ctrl+Shift+F** on Windows and Linux |
| Narrow a resource list | Type `namespace:shop status:running restarts:>3` or use **+** to combine filters with AND or OR |

Find searches protected Secret values only after you reveal them. Click the filter field to reuse a recent filter.

## Superpowers

Under **Databases → IndentiaDB**, Kubedog reads Kubernetes objects first. **Look inside** lets it ask the pods of that workload for their licence, readiness and metrics without logging in. **Stop looking** works even with no running pods. A replacement workload needs permission again.

Search the [Superpowers catalog](https://kubedog.eaglet.nl/superpowers/) to find diagnostics for the tools running in your clusters. Choose **Auto**, **On** or **Off** in **Settings → Superpowers**. Start in **Incident Room → Needs a look** to see findings across enabled integrations.

| Investigate | Examples |
|---|---|
| Deployments and configuration drift | Argo CD, Flux, Tekton, OpenShift |
| Storage and recovery | CloudNativePG, Rook Ceph, Longhorn, Velero, MinIO |
| Identity and security | Vault, OpenBao, cert-manager, Kyverno |
| Networking and observability | Cilium, Istio, Prometheus, Grafana |
| Model serving and GPUs | vLLM, KServe, NVIDIA GPU Operator |

[Browse all features and integrations](docs/FEATURES.md) · [Watch the 50-second tour](https://kubedog.eaglet.nl/video/kubedog.mp4)

## Without internet (air-gapped)

For an offline installation, bring the matching package, `SHA256SUMS` and any required command-line tools into the network. The Mac disk image includes Apple’s notarization ticket. The Windows installer bundles its tools.

By default, Kubedog checks GitHub for a new version at startup and every four hours. When Homebrew installed Kubedog, it also updates itself and its lists and downloads the new version in the background. Installing it takes your click on **Restart to update**. With automatic checks enabled, the star button also uses the GitHub CLI, if installed, to check once per session whether your account has starred Kubedog. Only clicking the button can add a star.

Enable **Settings → About → Air-gapped** to disable automatic GitHub update and star checks, and the download in the background. About still shows project links and bundled logos. Links open in your browser only when clicked. To start offline from the first launch, set `KUBEDOG_AIRGAPPED=1` or select **Air-gapped** in the Windows installer (`/AIRGAPPED`, optionally with `/S` for silent installation).

In air-gapped mode, the AI Agent pauses reporting channels other than Slack, Mattermost and email. If you enable AI, choose a model reachable inside your network.

Optional in-cluster diagnostics need a helper image. Each release includes Linux AMD64 and ARM64 helper archives for mirroring. Configure your mirror under **Settings → Superpowers → Health (Network Lab) → Configure**.

## Check a download

Run the check in the directory containing the package and `SHA256SUMS`. Confirm that your package is listed as OK.

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
```

On Windows, run `Get-FileHash .\kubedog-*-windows-setup.exe -Algorithm SHA256` in PowerShell and compare the result with the matching entry in `SHA256SUMS`.

## Where your settings are kept

| System | Preferences |
|---|---|
| macOS | `~/Library/Application Support/Kubedog/prefs.json` |
| Windows | `%APPDATA%\Kubedog\prefs.json` |
| Linux | `~/.config/kubedog/prefs.json` |

Pasted kubeconfigs go in a separate `kubeconfigs` folder next to the preferences. Kubedog keeps login credentials in memory or the system keychain.

## Building it yourself

Install stable Rust, clone this repository and run `cargo run`. The [development guide](docs/DEVELOPING.md) covers tests, platform builds and the release process.

## Licence

Kubedog is available under the [Apache License 2.0](LICENSE). See [third-party components](THIRD-PARTY.md) for credits and notices.
