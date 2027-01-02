# Everything Kubedog does

The short version is in the [README](../README.md). This is the whole list.

- **Clusters:** a start page with every context from your kubeconfig files.
  - The gear in the upper-right corner opens Settings from every view, including pod details, split logs and the start page. Click it again to go back. The start page also has a Settings button under the cluster list.
  - The highlighted block is the selected cluster, whose details are shown next to the list; the tick in its circle
    says which clusters are picked to open. The two are apart: a click on a block selects, a click on a circle ticks.
  - Add more kubeconfig files, or paste a kubeconfig.
  - Give clusters short names and colours, and save groups of clusters to open together.
  - For accounts that can only see some namespaces, list them per cluster (wildcards allowed).
  - Kubedog asks each cluster once whether your account may read all namespaces (a question about rights; it
    lists nothing). If not, it never asks for all of them: it reads the namespaces listed for the cluster, or,
    with none listed, only the namespace of the cluster's context, and says so on the page. Secrets are asked
    about on their own: an account that may read everything but secrets gets secrets from that one namespace.
  - The same for what belongs to the whole cluster (nodes, persistent volumes, custom resource definitions,
    webhook configurations, the operators' kinds): Kubedog asks whether your account may list them and doesn't
    try when it may not, so nothing is refused. The page says your account can't read them.
  - The answers are kept on this computer, so the next start needn't ask. They're asked again when the kubeconfig
    says something else about the cluster (another address or another user), and on Refresh, a new login or a
    change of the cluster's namespaces. If your rights in a cluster change and nothing else does, press Refresh.
  - When something is held back, the cluster's settings (start page and Settings > Clusters) show a line
    **Restricted** with what your account may not read, and **Check again** to forget it and ask anew. Nothing
    is shown for a cluster without restrictions.
- **Several clusters at once:** each cluster has its own colour stripe in every list, the namespace
  menu is grouped by cluster, and every confirmation says which cluster it acts on.
  - The lists are one table over all open clusters: a Context column (sorted by the names shown), `cluster:shop` in
    the filter, and above the table a strip **All clusters 8 · shop 5 · lab 3**: how many rows each cluster has, in
    its colour. A cluster whose list wasn't read yet says "reading", one that refused it "not allowed", never 0. A
    click on a cluster shows it alone (the same as "All of shop" in the namespace menu); a click on it again, or on
    All clusters, shows all.
  - **Put a cluster aside:** with more than one cluster open, each row in the sidebar has a tick box before its padlock.
    Unticked, the cluster is in use no more: nothing of it is read or watched (its lists and watches stop and are
    dropped), and it is missing from every list, superpower, Needs a look, the Incident Room, the Ai Agent, search and
    what is sent to an AI. Its row stays, greyed, with no padlock, so a tick brings it back and it is read like a
    cluster just opened (the Incident Room and the Ai Agent count what they find as there before, not new). The
    last cluster in use can't be unticked (its tooltip says why). Unticking the cluster that was shown alone shows all
    that are ticked. Unticking keeps the list filter and clears a namespace choice only if it was tied to the
    cluster you unticked. Names selected across clusters stay selected, even when several clusters have the same
    namespace name. The top of the sidebar says "2 of 3 clusters". Which clusters are ticked is kept with the open
    set, so after a restart ("Reconnect" at start) the same ones come back ticked and unticked; going back to the
    start page and opening again ticks all. A picture: `KUBEDOG_SHOT_ASIDE=name,name`.
  - The colour also marks the node cards of Cluster > Overview (each cluster's nodes together), the cluster cards
    under Resource Usage, and the "can't list" notes above a list. Settings > Clusters picks a cluster's colour
    (8 to choose from) and short name.
- **Overviews that lead on:** a click on a health bar or an "At a glance" tile opens the list behind it.
  Pod, deployment and warning counts follow the selected namespaces. CPU and memory open the nodes with
  the busiest first, warnings open Events with the warnings first.
  Under what's in use, the CPU and memory tiles say how much of the nodes is reserved by pods (their requests), in
  every namespace, amber from 90%; hover for the amounts. It's left out when the nodes or all the pods of any
  cluster shown aren't read. "Requests / Allocatable" under Resource Usage is the same sum per cluster.
  An empty Events list shows no warnings once loaded. The overview says when Events are still loading,
  and names the namespaces or clusters whose Events were refused or couldn't be read.
  The order applies even when the column is hidden. Tiles based on Grafana open its list of nodes.
- **Lists of every common kind:** workloads, networking, configuration, storage, access control,
  CRDs.
  - CPU and memory bars, a filter box and sorting. Back and Forward remember the list's sort column and direction.
  - **Lists stay current by themselves** (Settings > General > Refresh, "Follow changes instead of reading again",
    on to start with). The lists of the page in front are read once; after that the cluster tells Kubedog what
    changes, so nothing is read again every few seconds and a change shows at once. For that a kubectl keeps
    running per list: at most 8 per cluster, ended half a minute after you leave the page, and each ended and
    started again by itself every minute. When a watch ends any other way (the cluster can't be reached, a kubectl
    that failed, one that hangs), the list is read again, so an error shows as it did before. Where it can't be done the list is read again as before, every
    few seconds: secrets (always, so their values never come along), an account that reads only some namespaces
    (read again each time, by address),
    custom kinds, a cluster or kubectl that doesn't answer that way, and for ten minutes after a watch couldn't be
    kept up. The refresh button reads the page's lists anew.
  - **Lists are read by their address in the cluster, not by name.** Asked by name (`get pods`), kubectl first
    asks the cluster for everything it offers: about a hundred requests, which takes seconds through some proxies,
    on the first read and again every few hours. By address it asks once. So also for an account that reads only
    some namespaces (each namespace by its address, side by side), for the list of namespaces, when lists aren't
    followed, and for the question about rights: that is the smallest read of the list (one object at most), and
    only the cluster's plain refusal counts as a no. One slow question keeps no other read of the cluster waiting.
    Still asked by name: secrets (so their values never come along, and the question about them, asked only when
    secrets are read), usage (`kubectl top`), custom kinds, and a cluster that doesn't know the address.
  - **Rows show while a list is still being read:** the first time a list is read, its rows appear as they arrive
    ("86 so far, still reading"), and with one to three namespaces chosen those are asked for on the side and are
    usually there first ("Still reading the other namespaces"). Only the table shows such rows: everything that
    concludes something (the Service Map, the Incident Room, the Ai Agent, Security, counts) waits for the whole list.
  - **A red state says why on a click:** a pod's Status (CrashLoopBackOff, Error, ImagePullBackOff, Pending…), the
    Ready of a deployment, stateful set, daemon set or replica set, a job's Status and a cron job's Last Run open a
    panel below it, and the list stays. It says what Kubedog makes of it (the pod's or workload's verdict and the
    likeliest causes, with the warnings about it), and for a container that crashed the last lines of the run that
    crashed (`kubectl logs --previous`, else the run there is), read only on the click and never followed. **Logs of
    the crashed run** opens the pod's Logs on that container with Previous on; **Open** opens it. Esc, a click beside
    it, or another page closes it. Nothing is changed.
  - **Lists as they were last time** (Settings > General > Refresh, on to start with since 0.16.0; an older
    settings file is switched on once, and switching it off holds): Kubedog keeps the rows of
    the lists you looked at in its own folder on this computer, inside your own profile (names, states, images,
    addresses; never secrets or events, never whole objects; a week at most) and shows them at once when a cluster is
    opened, under "As it was 2 h ago, while the cluster is read", until the cluster has answered. Such rows can be
    read and opened, not ticked or acted on. Kept with them, per cluster: the names of its namespaces (so the
    namespace menu is filled at once) and which superpowers it had (so the sidebar is whole at once; it shows the
    entry and reads nothing from it). Both only for the same address and account, and replaced by the cluster's own
    answer. Nothing kept reaches the Incident Room, the Ai Agent, AI, channels or counts. Switching it off removes
    all of it.
  - **A cluster read per namespace is read again less often on Windows when its reads take long** (same settings,
    on to start with, shown on Windows only): an account that may not read all namespaces needs one kubectl per
    namespace for every read, and starting a program is slow there. Such a cluster's list rests at least four
    times as long as its last read took, two minutes at most; a quick read changes nothing, and other clusters open
    beside it keep their own pace.
  - **How long the last reads took** is listed in Settings > Doctor, under **Speed** (the slowest six of the open clusters, with
    the time until the first rows, the size, and whether the list is followed): the place to look when a cluster
    feels slow.
  - **Where the time goes**, right under it: **Measure** starts kubectl once without asking a cluster, and asks
    each open cluster for its version (reading only). It then says which of three it is: starting kubectl is slow
    on this computer (a virus scanner is a usual cause), the way to the cluster is slow (a proxy, a VPN, the
    login), or the lists are big.
  - A pod's age is bright yellow while it's written in seconds and a soft, pale yellow while in minutes; from hours on it's plain.
  - An ingress's hosts are shown as addresses (`https://shop.example.com` when the ingress has a certificate for the host,
    `http://` when not); a click opens the page in your browser. A wildcard or a rule for every host is shown, not linked.
  - **Copy icons:** next to every address Kubedog shows there is a small copy icon (drawn, not a font glyph; it stays
    visible when a long address is cut, and the tip has the whole). A click copies the full address (the tip says
    "Copied" for a moment); the address itself stays a link that opens in the browser when it can be opened (`http`
    or `https`, not a wildcard, a pattern or TLS passed through). Seen in: the ingress list and page (a path copies
    `scheme://host/path`), routes and HTTPRoutes (OpenShift Route host, HTTPRoute hostnames), Network > Ways in, the
    ways in of a pod, an X-ray and the pages of Dex, vLLM, Redis and Postgres, port forwards (`localhost:port`), Argo CD
    (its links, the repo column), alert runbooks, the Grafana, Aqua and Proxmox addresses (page and Settings), the update page,
    Releases and Aqua links (a cell with a link or a repo address). Copying is local: nothing is asked of the cluster, and
    only addresses already on screen are copied, never a secret.
  - **Services** have a copy icon on the Ports column (it copies `name.namespace.svc:port` of the first port; the tip
    lists it) and an **Endpoints** card on the service's page: one block per port with the in-cluster name
    (`name.namespace.svc.cluster.local:port`, "if the cluster's domain is cluster.local") and the short one, the Cluster IP
    (`headless: one address per pod` for a headless service), the node port (`<node InternalIP>:nodePort` when the nodes
    were already read, else "any node's address:nodePort"), the load balancer's address or "waiting for an address", the
    external IPs, and for ExternalName the external name. A load balancer address of a web-looking port
    (http, https, web, 80, 443, 8080, 8443) is also a link; the in-cluster ones only copy.
  - **Ingresses** also say what answers behind them (**Backends**: `3 of 3 pods ready`, `service docs not found`, `no pods`,
    or `not known` when the services or endpoints can't be read), from the lists of services and endpoints. **Check**
    (the Answer column) asks the ingress's addresses from this computer when you click it, with the Network Lab's test:
    the answer, how long it took and how many days the shown certificate still holds. Nothing is asked without a click.
    **By host** (a switch above the list) shows every host once with all its paths, the service behind each and its
    state, which ingress it's from, `no certificate` for plain HTTP, and a warning when two ingresses claim the same host
    and path.
  - **Volume claims** have a **Files** tab: the same read-only explorer as a pod's, through a running pod that has the
    claim mounted (it says which, and where the volume is). **Folder sizes** in the explorer adds up each folder of the
    one you're in (it runs `du` there, only on a click), draws every row as long as it weighs and can put the largest
    first: what fills a disk is found in a few clicks. A claim that was just made bigger says so while the node still
    reports the old size, instead of "Nearly full", shows the file system and the claim side by side, and reads the
    figures again every 15 seconds until they agree; it also says whether its storage class lets it grow.
  - **Network policies** show how many pods each is about and what its ingress and egress let through (`all denied`,
    `2 allow rules · 5432, 53/UDP`, `not restricted`). **Who may talk to whom** (a switch above the list) reads all
    policies of one namespace together: a grid of its workloads, from each to each and to and from outside the cluster,
    with `no`, the ports that are let through, `open` where no policy is about it, `depends` where it hangs on
    addresses or labels that can't be read, and `not known`. A click on a cell says why, out of the one and into the
    other, with the policies that decide. It uses the same rules as "Can A reach B" in the Network Lab, admin policies
    included (where your account can't see those, it shows what the network policies say and says so); it's what the policies say, nothing is sent to try it, and it says when the cluster's network doesn't keep
    to policies or has kinds of its own (Cilium, Calico, Istio) that aren't looked at. **What to look at** lists
    workloads without any policy, workloads whose egress is limited without port 53 for DNS, policies that select no
    pod right now and rules for a label no pod has, with the nearest label that pods do have. Rules about other
    namespaces and address ranges are listed in words below the grid.
  - **Find in the current pane** with Cmd+F on Mac or Ctrl+F on Windows and Linux. Lists and logs focus
    their existing filter. In logs, choose Highlight only to keep the surrounding lines. Cmd+K or Ctrl+K
    still searches pages and objects across Kubedog.
  - On detail pages the Find field stays in the navigation row. Click it to show the controls.
    The coloured dot offers gold, blue, green, pink, a red outline or a purple underline. The choice lasts
    for this session. On narrow windows, open the … menu to see the controls.
  - In the Find bar, use **Aa** for exact case and `.*` for a regular expression. Enter or F3 moves to
    the next match, Shift with either goes back, and Escape closes Find. Marks on the right show where
    matches are. Search covers displayed details, YAML (including edits), ConfigMaps and open text files.
    Secret keys are searchable. Reveal a protected value before searching it. Leaving the Secret clears Find.
  - In Settings, dots beside section names suggest where to look. In AI chat, focus the conversation to search it locally.
    In a terminal, Cmd+F on Mac or Ctrl+Shift+F on Windows and Linux searches a snapshot of scrollback.
    Escape returns to the live shell. Ctrl+F stays available to the shell on Windows and Linux.
  - The **+** beside the filter box offers fields, Any text, exclusions and Clear all filters. Hover over the information icon for help. Auto accepts any of the values
    for one field and combines different fields. AND (`match:all`) requires every positive condition, while
    OR (`match:any`) accepts any one. Exclusions always apply. Separate plain words can match different
    columns. Use `text:web` to make a removable text chip or `-text:web` to exclude matching rows.
  - The Filter box at the top remembers the last ten filters you used (a filter counts when you leave the box
    with it, or press Enter). A click in the box opens **Recent filters**. Pick a row to reuse it or click its × to forget it.
    Filters stay on this computer and aren't in the settings file.
  - **Chips in the Filter box:** on the lists of objects, `key:value` words become chips to the right of the **+** button, each
    with an x: `namespace:shop` (or `ns:`), `name:web`, `status:crash`, `node:node-1`, `label:app=web` (or
    `label:app`), `cluster:shop`, and any column of the list by its name with dashes (`restarts:>3`, `age:>1d`,
    `age:<1h`, `last-restart:<10m`, `pod-ip:10.0`, `ready:0/1`; on Events `kind:Pod`). A namespace and a node are
    named in whole, the others are found anywhere in the column; `*` stands for any letters (`ns:shop*`);
    `>`, `<`, `>=`, `<=` and `=` compare numbers and times (`s`, `m`, `h`, `d`, `w`); a `-` in front leaves those
    rows out (`-namespace:kube-system`). In Auto, the same key twice means either, different keys mean both. Words such as `nginx:1.25` or `10.0.0.1:80` stay plain words (only a known key makes a chip).
    A right-click on a namespace in a list, or on a pod's status, offers **Filter this namespace** or **Filter this status**.
  - A word becomes a chip when a space follows it, on Enter or when you leave the box; Backspace in an empty box
    takes the last chip back into it to change it. While typing, the keys that start so are offered under the box,
    and after `key:` the values the list has (namespaces, nodes, statuses, labels, with how many rows have each;
    examples for numbers and times). A click takes one.
  - Chips are part of the filter's text: they're kept and linked across pages as the filter is, and remembered among
    the last ten filters. Pages that aren't lists of objects show them faint, filter only on the plain words, and
    say so in the chip's tip. When there's no room for them all in the top bar, a "+3" stands for the rest (its
    tip names them, a click puts them back in the box).
  - When a resource list has no matches, **Clear filter** removes the search text and chips while keeping the namespace selection.
  - Buttons answer the mouse: lighter under it, and lit for a moment after a click. Copy in a pod's logs also says how many lines it copied.
  - Columns you can show, hide and reorder: the sliders icon at the top right opens a list where you
    drag rows to order them and tick them to show them (or drag the table's headers). Extra columns
    are available, such as CPU and memory requests and limits, images and labels.
  - Column widths that use the room a big window gives.
  - The Context and Namespace columns are as wide as the longest name in them, so short names leave the room to the rest.
- **Object pages:** Overview, YAML, Events (only for kinds that have events) and Logs. Logs is a tab of its own, right
  after Overview (for pods and the workloads that have logs: before Containers), also reached with the L key and from
  the right-click menu; there is no separate Logs button on the right any more.
  - **Pods:** whether it's well and why not, its conditions, right below that the image of each container in
    large letters with its tag as a pill and the digest it started from (a click copies the image; no tag is
    marked, as the runtime then takes "latest"), and where it's reached from outside: each address of the ingresses
    and routes (OpenShift's and the Gateway API's) to the services that send it traffic, with the ingress or route and
    the service; a click offers Open in the browser, Copy the address, and opening the ingress, route or service
    (when none: "only reached inside the cluster"), a live X-ray (ingresses and routes, the
    services behind them, its containers as tanks of memory, what they hold; all of it clickable), a card per container (CPU, memory, what's asked for
    and allowed, image, logs, shell, files) and how it came up. Tabs: Containers; Environment (secret
    values blurred, read when clicked); Network; Scheduling (tolerations and wishes in words, and which
    nodes would take it); Storage (disks and `df`); Files (a read-only explorer that runs `ls` and
    `head` in the container after a click); and What if (it's deleted, its node fails, its memory keeps
    growing, its configuration changes).
  - **Namespaces:** the counts of pods, deployments, stateful sets, daemon sets, services and volume claims are
    links: one opens that list, narrowed to this namespace (and this cluster), with an empty filter box.
  - **Nodes:** gauges, usage history, allocation, the busiest pods, pods per namespace, conditions
    and taints.
  - **Secrets:** the list holds names, types and key names only; Kubedog never gets the values for it. The
    values of one secret are read when you open its page, and leave memory when you leave it. Certificates are
    decoded in full; other values are blurred until clicked. Config maps and secrets can be edited as key/value
    pairs; what's saved goes to kubectl on its input, not on its command line (on Windows it is still on the
    command line).
- **Logs:** for pods and whole workloads, with level detection and filtering, live follow and how much to read:
  the last 100, 300, 500 or 1000 lines, a time back (1 minute to 1 week), new lines only, or everything. The last
  100 lines is the start until you choose another one (Settings > Logs > Start with keeps it). A "10m" saved
  before, when that was the start, becomes the last 100 lines once (also from an imported settings file); "10m"
  chosen again after that stays. kubectl counts the
  lines per container (and per pod of a workload), so the page says "of each container" where there are several.
  - **Display** groups timestamps, source names when available, structured fields and text size. **Wrap** stays on the toolbar.
    **Copy all** copies the entire retained log, including filtered lines. **Copy shown** respects the filters.
    **Warnings+** shows warnings, errors and fatal lines. Shift-click a level to isolate it. **All** brings the other levels back without clearing your search.
    When no lines match, **Reset log filters** clears the text and restores all levels.
    **Previous** pauses Follow while you read the previous container's logs.
  - A workload's logs, and a pod's with several containers, start every line with where it's from, such as
    `[pod/web-1/app]`. **Pod names** (or **Container names** for one pod) under **Display** shows or hides that; it's
    remembered, and also in Settings > Logs. While hidden it isn't searched by the filter and isn't in what Copy
    gives. Side by side, the same switch is there when a pod shows several containers.
  - The text typed in the filter box is marked in every line that has it (dark letters on bright yellow, so it
    stands out on warning and error lines too), in any case, and the page says how many
    lines have it ("12 matches · 340 lines"). **Highlight only** next to the box keeps every line on screen and
    only marks the text, so you see what happened around it; it's remembered. The same box and switch work on
    the logs of pods side by side and on their merged list.
  - The ↑ and ↓ buttons next to the count (or Enter and Shift+Enter in the box) go to the line with the text
    before and the next one, round at the ends; the line gone to gets a ground of its own and the count says
    "3 of 12 with it". From the end of a log, ↑ goes to the last one. Side by side, the lines of all pods are gone
    through in time order: the pod with the line scrolls to it and, with Scroll together, the others to that moment.
  - **Display → Fields** shows JSON lines, and `key=value` (logfmt) lines with a level, time or message, as
    their level, their time (without the day) and their message, then the other fields as small `key=value` chips
    (nested ones as `trace.id`). Up to six are shown, then "+4 more"; a click on the line shows all of them, one
    under the other, and a click again closes it. A click on a field's value puts it in the filter box, to see only
    the lines with it. Other lines are shown as they are. It works on a pod's logs, side by side and merged; it
    isn't saved, and Copy still copies the lines as kubectl gave them.
  - **Marked lines:** a click in the narrow gutter in front of a line marks it (a bar in the accent colour), again
    unmarks it. "Marked 2" beside the search controls lists them (time, level and message, or the line's start; side by side,
    with the pod's short name) and a click goes to one; "Unmark all" is at the end of the list. A marked line
    hidden by the filter or the levels is greyed in the list. Marks live only in memory, with that log: reading the
    log again, Clear, or leaving it forgets them, and they're never saved (logs can hold secrets).
  - **Download** (beside **Copy all** or **Copy shown** for multiple pods) saves a log as a file in Downloads
    (`<pod>[-<container>]-<YYYYMMDD-HHMMSS>.log`, the time in UTC; the home folder when there is no Downloads; never
    replacing a file, a second one gets -2, -3; readable by you only). The menu has **What's shown** (the lines in the view
    now: levels that are switched off aren't in it, and the filter hides lines unless Highlight only is on), **Only
    lines with "text"** (when the filter box has text, also with Highlight only on), and every choice of the Since box
    but New lines only (100 lines to 1 week, Everything), which **reads the log again from the cluster** with the same
    container, Previous and timestamps as the view, without the filter, written to the file as it arrives (Everything
    may be big and isn't held in memory), without freezing the window. It says "Downloading…", then where the file is
    and how many lines, with Show in Finder (Explorer, or the folder). Lines keep their timestamps when the view has
    them, and where a line is from when that is shown. Several pods side by side: one file with the pod's name in front
    of every line (time order when merged). A pod that can't be read is named, and what was read is kept. Nothing
    of it goes anywhere else, and a picture writes nothing.
- **Logs of 2 to 4 pods side by side:** tick them in the pod list and choose Logs (in the bar of what's ticked, or
  "Logs of all 3" in the right-click menu). With more than 4 ticked, the last 4 ticked open. The ticks go as the
    page opens, so nothing is ticked any more when you come back to the list.
  - The Logs and Shell buttons in a ticked pod's Controls do the same: with 2 or more pods ticked, a click on one
    of them opens the ticked pods side by side (the last 4 ticked; the button's tip says so). On a pod that isn't
    ticked, the button opens only its own pod.
  - The page is divided: 2 side by side; 3 as two on top and one below; 4 as quarters. In a small window the parts
    are one below the other and the page scrolls. A click on a part's title makes it full size, again brings the
    division back.
  - Each part says its pod, namespace, cluster (when several are open), has a colour of its own, its number of
    lines, warnings and errors, "live", and its own error when its log can't be read. The container is chosen per
    part; a pod with several containers shows their lines in time order.
  - One set of controls for all: filter, levels, how much to read (lines are of each pod and container), Follow,
    Timestamps, Previous, Wrap, Copy and Clear.
    With Timestamps on, the time in front of each line is in the colour of your theme, so it stands apart from
    the line itself.
    **A−** and **A+** change the text size while reading, for one pod and for pods side by side; it's the same
    size as in Settings > Logs. Every terminal (the one at the bottom, the Shell page, shells side by side) has
    the same two buttons for one size of their own, kept in Settings > Terminal.
  - Scroll together (on to start with): scrolling one part moves the others to the same moment; back at the end,
    they follow again. Timestamps are always read for this, and shown only when ticked; when lines have none it
    says so.
  - Merged: all the pods' lines in one list in time order, each with its pod's colour and short name. A line
    without a timestamp stays after the line before it; lines of the same moment keep the order of the parts.
  - Pods of several clusters can be ticked together; each keeps its cluster. The logs stop when you leave the page
    (Back or Esc), and when a cluster of theirs is closed.
- **Shells in 2 to 4 pods side by side:** "Shells…" for what's ticked opens a built-in terminal per pod, divided the
  same way. They open right away, like a shell in one pod (no lock, no question). The last 4 ticked, and only running pods:
  one that isn't is named and nothing opens.
  - Every shell has its own input. Typing goes only to the shell you clicked, which has a coloured frame and says
    "typing here"; a click outside the shells stops typing. There is no typing in all of them at once, on purpose.
  - They always use the built-in terminal, whatever terminal is chosen in Settings. They keep running while you
    look elsewhere in Kubedog, also when you switch clusters (their titles then name their cluster). They end only
    with "End them and go back", which Back on their page asks while a shell still runs; Esc is left to the shells.
- **Custom resources:** every CRD of the open clusters in the sidebar, grouped by API group (with
  sub-groups such as cert-manager.io → acme) and a filter.
  - Each kind opens a list with its own printer columns; Argo CD Applications have Project, Sync,
    Health, Repository, Revision, Destination, Auto-sync, Prune and Self-heal, in a GitOps group.
  - Each object has Overview (fields, conditions, labels, spec and status), YAML and Events tabs, and
    can be deleted.
- **Needs a look:** the first tab of the Incident Room (see below), always there (its own switch, `needs`, can be Off
  like the others: then the tab is gone and nothing is read for it). One list, worst first (failing before waiting,
  then what weighs more), of what needs a person across
  every superpower found in the open clusters: per item the superpower, the object, what is wrong, why in plain words
  and what to do (the full text, with what the operator itself said, is in the tip). A click opens that superpower's
  page on the object (Argo CD's page on the app, the Postgres cluster, the model server, a custom object's page, the
  Incident Room's "Why is it broken" for a node or workload).
  - *Where it comes from:* each superpower hands over its items through one small function built on what its own
    page already decides (`SOURCES` in `src/app/attention.rs`; another superpower is a line and a function):
    Incident Room (nodes, workloads and claims that are red or amber: the likely cause is the open case's, else the
    first clue of "Why is it broken" that speaks for a cause, with what to do; a click opens "Why is it broken" on it;
    this is what the room's old "What is wrong now" card showed), Argo CD (the apps that need a look, with the
    cause Argo CD's page gives), Certificates (expired, renewal overdue or failing, not ready; issuers that aren't
    ready), External Secrets (stores that aren't ready, secrets that can't sync or are late), Postgres (a cluster's worst
    health check; advice such as "No standby" is left out), Elasticsearch (red or yellow), vLLM (a broken, over-loaded
    or partly placed server), Backups (a schedule whose newest Velero backup failed or only partly worked, a storage
    location that can't be reached), Ceph (HEALTH_WARN or HEALTH_ERR, with Ceph's own words), and every other operator
    that shows its objects by their conditions (Flux, Kafka, Flagger, Keycloak …): what is Failed or not Ready, with
    what the operator says. Not listed: things that are new (under ten minutes), stopped on purpose (suspended,
    hibernated), or not known yet.
  - *What is read:* only what those superpowers already read for their pages. A superpower that is Off is not read and
    not listed; with Auto, one that isn't found isn't either (Postgres and Elasticsearch count as found when their kind
    is installed). Nothing changes in a cluster.
  - *The page:* a headline ("21 to look at, 13 failing"), a tile per superpower with its count (a click lists only
    those), the list (12 first, "Show all"), the page's filter box narrows it, and "What was looked at": per
    superpower "n to look at", "all well", "reading…" or "not all read" with why, so an empty list isn't trusted more than it
    should be.
- **Incident Room:** one entry under Superpowers, one page with tabs, in this order: **Needs a look** (where the room
  opens; see above), **Ai Agent** (with "1 new" on the tab when there's a new case; the sidebar entry says it too),
  **What changed**, **Why is it broken**, **Errors in logs**, **Can A reach B**, **Compare clusters**, **Drift from Git**.
  The tabs are the pages Needs a look, the Ai Agent and the room had before; each keeps what it reads and draws.
  Settings > Superpowers keeps the ids it had: Incident Room (`incident`) is the switch of the room and the Ai Agent,
  and Needs a look (`needs`) sits indented under it as the switch of its tab; Off hides only that tab, and reads
  nothing for it. With Needs a look Off the room opens on the Ai Agent; with the Incident Room Off only Needs a look is
  left, and with both Off the entry isn't shown. Search (⌘K) finds "Incident Room", "Needs a look" and "Ai Agent";
  favourites and the page opened last that were saved as Needs a look, Ai Agent or the Incident Room open on that tab (while it is shown). The room's "What is wrong
  now" card is gone: Needs a look lists the same things.
  - *What changed:* a timeline of changes (with before and after), rollouts, warnings, restarts and who
    wrote what. Details of changes are remembered while Kubedog is open.
  - *Why is it broken:* follows an object's chain (ways in, services, pods, nodes, disks, configuration,
    what it calls, recent changes) and names the likely cause with its evidence.
  - *Errors in logs:* several apps at once, the same errors put together, new ones marked.
  - *Can A reach B:* from services, endpoints and network policies, with the rule that decides.
  - *Compare clusters* (or a saved snapshot; values are in it as fingerprints only) and *Drift from Git*.
- **Network:** one entry in the sidebar, one page, with tabs at the top: **Health** (the Network Lab, below), **Ways in**
  (the Gateways page: ingresses, routes, Gateway API, Istio, Traefik, APISIX; shown when found), **Load balancer addresses**
  (MetalLB; shown when found) and **Can A reach B** (the same page as in the Incident Room). A tab whose source isn't found,
  or whose switch is Off, isn't shown; with none left there is no entry. In Settings > Superpowers the three switches
  keep their old names and choices (Network Lab, Gateways, MetalLB), indented under Network; the Network Lab's own switch
  covers its two tabs, Health and Can A reach B. Needs a look, search (⌘K, also by the old names) and saved pages open the
  right tab.
  **Health** (was the Network Lab): is the network well, from what the cluster says itself (what makes the network, OpenShift's
  own connection checks, services with nothing behind them, address pools, and from Grafana full connection
  tables and dropped packets), and **tests from this computer**: a typed address, or every route, ingress and
  load balancer at once, step by step (name, connection, TLS, answer) with where it stops. Only by a click;
  certificates are always checked, redirects are shown and not followed. **Can A reach B** (its own tab of the Network, and also in the Incident
  Room): the path as it should be, from outside or a pod through routes, service and endpoints to the pod, or out
  of the cluster, with network policies, admin and baseline policies, egress firewalls and IPs, networks of their
  own, and traffic-policy traps; every step says yes, no, maybe or not known. **From a pod:** one or many pods to
  one or many services or addresses, tried for real with what their containers have (behind the lock and a
  confirmation), as a table next to what was expected, and a list of what was run. On OVN-Kubernetes also **Ask OVN**:
  `ovn-trace` in the OVN pod computes the path of a made-up packet and names the rule that drops it. (Tried with
  OVN itself, not yet in a cluster.) **Packets:** opens pcap and pcapng files and says what went wrong in them, from
  headers only: names not found, refused and unanswered connections, resets, packets sent again, TLS alerts,
  packets that are too big; each conversation as a picture of arrows. None of it goes to AI. **Helpers** (off for every
  cluster until switched on in Settings > Superpowers > Health (Network Lab), then behind the lock and a confirmation): a short
  capture at a pod or node, and tests beside an app that has no tools, from a namespace or from a node. A helper has
  Kubedog's label only, no token, ends by itself and is removed. (Tried in a kind cluster, not on OpenShift.)
- **Shell:** full-size terminals, each set up for one cluster: kubectl, helm, argocd (`acd` uses your cluster rights
  instead of a login), the CloudNativePG plugin, oc, k9s and whatever else is on the computer use that cluster and
  namespace. `kx` and `kn` switch them for that shell only; your own kubeconfig is never changed. While a cluster is
  protected, zsh and bash ask before a command that changes something (a reminder, not a wall: scripts and programs like
  k9s don't ask). A panel lists ready commands for the tools you have; a click types one, you press Enter.
  On Windows it's PowerShell, or a Linux in WSL (Settings > Superpowers > Shell, or the + menu): the tools are that Linux's, the
  clusters are the ones opened in Kubedog. Kubedog doesn't install tools there: kubectl has to be in that Linux, and
  helm, argocd and the others if you want them; the shell and the panel say which are missing. A Linux that runs now is
  listed first, whatever it's called. (The Linux side was tried in Ubuntu and Debian; not yet in WSL itself.)
- **The whole app through WSL (Windows, Settings > Superpowers > Shell):** with a Linux chosen for the Shell, a tick makes all of
  Kubedog work through it: kubectl and helm run in that Linux, and the clusters are the ones in its own kubeconfig
  (`~/.kube/config` there, or what `KUBECONFIG` says in its shell), so logins made there work in Kubedog. The
  kubeconfig files added in Kubedog aren't used meanwhile. Not yet tried on a Windows PC with WSL.
- **Readiness:** before an upgrade, a drain rehearsal, what expires, efficiency (what's used, reserved and wasted),
  and old config. (Who may do what, and what's unsafe, moved to Security > Access and Security > Findings: the
  tabs Readiness had for them are gone, and nothing in the ready-to-upgrade answer used them.)
  - **Efficiency** (the tab that was called Waste): per cluster, CPU and memory as one bar each in three parts: in
    use now (from metrics), reserved by pods but idle (requests minus use, per pod), and never reserved (what the
    nodes can give minus all requests); pods without a reading yet are shown apart. Then namespaces ranked by what
    they reserve and don't use, and the workloads that ask for more than they use. A request is suggested (with
    Copy and Apply, which asks first, through the lock) only from a whole day of history in Prometheus: the 95th
    percentile of CPU and the most memory of each container over the past day, with half as much again. That day is
    read through the Grafana set up for the cluster in Settings > Superpowers > Nodes (Grafana), only once you've logged in to
    it, at most every half hour, with three fixed questions; no other connection is made. Without it, or with less
    than a day of readings, it says "needs a day of history from Prometheus" and suggests nothing (before, a
    suggestion came after about ten minutes of Kubedog's own readings). Where only some namespaces are read, it says
    so, and what's never reserved isn't known; where nodes can't be read, neither.
    **Ask for less than they use** lists deployments, stateful sets and daemon sets without a CPU or memory request
    (what a pod got from a LimitRange or an autoscaler counts as one), or whose pods use more than they ask for, each
    pod's own shortage added: memory from any reading, CPU only from a whole day, as it comes in bursts; it says for
    how many workloads CPU isn't judged. The suggestion is made the same way, from the container's own day, never above
    its limit (also one that only its pods have, from a LimitRange), and only what has to change is set. With several
    containers, or with requests set on the pod as a whole, a workload is listed without a suggestion. Apply's question
    says what happens: pods with update strategy OnDelete keep the old requests until they're deleted, Git may put the
    old values back, and more requests need room in the namespace's quota and on the nodes (Kubedog doesn't check
    that). Lists that couldn't be read are named at the top and in these tables, never shown as "None".
  - **Ready to upgrade?** The top of the Upgrade tab gives one answer per cluster, made of five checks, each with
    what it found, why it matters and what to do, the worst first: *old APIs* (from the API server's own counters,
    read only after a click on "Check for old APIs in use"; one that goes in the next release is red, a later one
    yellow), *drains* (budgets that allow no pod to go now, told apart as "fewer healthy pods than it needs" and
    "so strict that none may ever go"; Postgres clusters of CloudNativePG, which move their primary first, don't
    count), *nodes* (the answer of "Can it lose a node?" below), *certificates* (cert-manager's, and the TLS secrets
    once "Look at TLS secrets too" is pressed: only the public certificate is read, never a key; expired, under a week
    left, or stuck with under 30 days is red; under 30 days with nothing to renew it is yellow) and *other things*
    (the rows of the table below: nodes behind, webhooks without an answer, old custom kinds). A check that wasn't
    made says so and offers the button; the head says "Not ready: N of M checks fail", "Nearly ready", "Nothing in the
    way so far, but N checks haven't been made" or "Ready". Off in Settings > Superpowers (Readiness) reads nothing.
  - **Can it lose a node?** At the top of the Drain tab, one sentence for the whole cluster: each ready node is taken
    away in turn and its pods are put on the others by what they ask for (cpu, memory, number of pods), taints, node
    selectors, required node affinity and pods that must keep apart from their own app. Then the nodes that can't be
    lost and which pods would have no place and why; apps with all their pods on one node (or a single pod); budgets
    that allow no pod to go, which hold up a drain (a node that fails isn't held up by them); pods nothing makes
    again; and what pods ask for of what's left without the biggest node. A guess, not a promise: other affinity,
    even spreading, where disks can be attached and nodes an autoscaler would add aren't looked at. Where Kubedog
    sees only some namespaces, or nodes can't be read, it says the answer isn't known.
  - **Old config** (its own tab, and a card on each workload's page): pods whose container started before a config
    map or secret was written, and that take it as variables (`env`, `envFrom`) or as a single file by `subPath`,
    which don't follow changes. It says which pods, which config map or secret, which keys or file, when it was
    written, and what to do; on the workload's page a Restart button asks the usual way (lock and confirmation).
    Only names and who wrote each and when are read (`managedFields`), never values; a write of the values counts as
    "changed", any other as "written" (Kubernetes doesn't say whether the values differ). Secrets' times are read
    only after a click on "Check the secrets' times". Accounts that see some namespaces are told only those are
    looked at.
- **Operators:** pages for Argo CD, External Secrets and Vault, cert-manager, Rook Ceph,
  Prometheus, gateways and routes, GPUs, backups (Velero, Kasten; see below), Flux as a chain, Flagger's canaries;
  Strimzi, Redis, MongoDB, IndentiaDB, RabbitMQ, Tekton, Kyverno and Gatekeeper, Crossplane, Longhorn, MetalLB and Keycloak by their own columns
  and conditions. They appear by themselves when a cluster has them.
  - **Certificates: why one is stuck, and what uses it.** A card lists the certificates that need a look, the worst
    first. For each: its request, order and challenge as cert-manager made them, and the issuer, read as one chain
    and said in plain words with what to do: the issuer isn't there or isn't ready, a request nobody approved or
    that was denied, a challenge that fails (HTTP-01 answered 404, a redirect or a server error; DNS-01 with a
    zone not found, a refused login or a record that doesn't show up; the authority's rate limit, CAA, a name it
    refuses), a missing secret or key pair, Vault refusing, and the wait between tries (an hour, doubling, up to 32
    hours, with the `cmctl renew` that asks at once). The table gains "Why" in these words and "Used by": the ingresses
    and Gateway API gateways whose TLS names the certificate's secret ("not known" while they're unread). The
    request, order and challenge lists are read only once a certificate isn't well, so a healthy cluster reads no
    more than before. Not covered: the solver's own pods, workloads that mount the secret, OpenShift routes, Istio gateways.
  - **Monitoring** (one entry in the sidebar, one page with tabs; it shows when the Prometheus Operator is found or a
    Grafana is set up): **Alerts** (the firing alerts, below), **Prometheus** (the servers, what each monitor selects, the
    rules) and **Nodes** (the nodes as a Grafana sees them, see "Nodes from a Grafana"). The switches in Settings >
    Superpowers are still `Alerts and Prometheus` (the Prometheus Operator's) and `Nodes (Grafana)`: a tab whose
    source isn't found, or is Off, isn't shown, and a cluster with a Grafana and no Prometheus Operator gets Monitoring with
    only Nodes. The old names (a saved last page, a favourite, ⌘K, a link from another page, the AI's page name) land on the
    right tab.
  - **Monitoring, Alerts tab: firing alerts first.** The alerts the Alertmanager gives (asked for after
    a click, as before, through the cluster's API with your own account) are grouped by what each is about, read
    from its labels (the pod's workload, or the deployment, stateful set, daemon set, cron job, job, autoscaler,
    volume claim, node, service or namespace it names; else "the cluster itself"), the worst first. Each alert
    has its level, since when, what it means and what to do in plain words for the usual kits (Kubernetes mixin,
    node exporter, cert-manager, Alertmanager, Prometheus, etcd), the alert's own text, and a Runbook link that only
    opens on a click. Clicking a group opens the workload. The alerts that fire on purpose (Watchdog) are named
    apart. Silences aren't read.
  - **Why and what to do** (reading only): on the pages of Strimzi, Redis, MongoDB, RabbitMQ, Tekton, Kyverno and
    Gatekeeper, Crossplane, Longhorn, MetalLB and Keycloak, every object has a state and a Why column made from its
    conditions, its status fields (Longhorn robustness and disks, Gatekeeper pod errors, Kyverno ready, MetalLB pools
    full, a phase stuck in Pending) and its pause marks and finalizers. Common failure messages of each operator are
    turned into plain words with what to do; a message not known is shown as it is, never hidden. The pods behind
    each object (found by the operator's labels and owners) show with their state, restarts and, for Tekton, the
    step that failed. A "Needs a look" card lists the objects that are not well, the worst first, and the operator's
    own pods. If the pods list was not read (a limited account), the page says so and does not call it fine.
    Flux: each stop in "Where it stopped" has why (source not reachable, login failed, chart or kustomize build
    failed, a step before it not ready, suspended, gave up retrying) and what to do. External Secrets: each
    ExternalSecret and store has why it doesn't sync (store not ready, provider refused, key or property not found,
    refresh failing), whether its store is there, and a sealed Vault is said. The rules are in `opwhy.rs`.
  - **GPUs: why something waits.** On the GPU page, pods that ask for a GPU (`nvidia.com/gpu`, MIG slices,
    `amd.com/gpu` and the like) and aren't placed, and device claims (dynamic resource allocation) not given their
    devices, each with a verdict: *none left* (the GPUs it may use are all taken) or *none fits* (no node has that
    resource, the nodes with it are reserved by taints, lack a label it asks for such as the card's model, or are
    short of CPU or memory; a device class that doesn't exist, or no device of the class has the model or memory
    asked). It's worked out from the nodes and the pods on them, and from the scheduler's own words when nodes
    can't be read. For device claims, the resource slices and device classes are read, and simple rules are checked
    (driver, attributes, capacity); other rules, and which nodes may take the pod, are left to the scheduler and
    shown as "not known". Accounts that see some namespaces are told GPUs held elsewhere aren't counted.
- **AI (optional, off by default):** an AI button at the top right opens a chat about the page you're on
  (lists, overviews, objects, configuration, networking, superpowers); go to another page and ask on. Explain
  buttons are in lists next to logs and shell, on objects, in the Incident Room and on log errors.
  - Auto uses Claude Code, then Codex, Ollama or LM Studio if they're on this computer, and nothing else.
  - Others are yours to choose: a server of your own that speaks the OpenAI way, a **LiteLLM** proxy (its address,
    a key if it needs one, its models read from it), **OpenRouter** (a cloud; a key, its models read from it),
    **Azure AI Foundry** (the address of your resource, a key, and the name of your deployment as the model; a
    Microsoft login isn't supported), Anthropic with a key, or a command of your own. Keys are kept in the
    system's keychain. A cloud is reached the way this computer reaches the internet (a proxy from the
    environment); a server or proxy of your own is asked directly. Kubedog can't see what a LiteLLM proxy passes
    questions on to: it counts as "your own server" unless its address is a known cloud.
    A click on such a provider's row in Settings > AI opens its settings right under it, whichever AI is chosen,
    with a button to try it with a made-up question and one to switch to it. A key is kept for the address it
    was typed for: another address has no key until you type one.
  - It gets numbered facts Kubedog found, and answers point to them. It has no access to the cluster itself.
  - *Look-ups* (off, ask each time, or by itself): it names one of a few ways of reading (a list, an object,
    events, logs, usage); Kubedog checks it, runs kubectl and gives the result back as facts. No secrets, no
    commands in pods, no changes, only the conversation's clusters, and the same filter and routing.
    Suggested changes are text; Kubedog never applies them.
    When it asks for a yes while the chat is hidden, the question is at the top of the window on every page,
    with Read it and No (the same yes as in the chat).
  - **Proposed changes as buttons** (when "may suggest changes" is on): the AI may end an answer by proposing to
    restart or to scale a workload that one of its facts is about. Under the last answer that shows as a button
    ("Restart deployment web…", "Scale deployment web to 3…"). A click only opens the same question as the
    workload's own Restart or Scale button, with the cluster's lock: nothing changes before you confirm it there,
    and the number of replicas can still be changed. Which workload it is comes from Kubedog's own fact, never from
    a name the AI wrote. No button for anything else: only these two verbs, only deployments, stateful sets and
    daemon sets (scale: not daemon sets), a scale from 1 to 50, three buttons at most, and only when the workload
    is still there. Nothing that deletes or drains, and the Ai Agent's own investigations get no buttons.
  - **A model per kind of work** (per provider, in its settings): one model for everything, or one each for Chat
    (the AI panel), Explain buttons and the Ai-health-agent; "same as Chat" is the start. For a server or proxy of
    your own (Own server, LiteLLM) you also say per model whether it runs on your own servers or in a cloud,
    which decides what may be sent to it. Kubedog can't see that by itself.
  - The model is picked from a pulldown, in Settings and in the panel: Codex, Ollama and LM Studio say which
    they have, Claude Code has its four kinds, a server is asked when you click. Others can be typed.
  - Claude Code is started without tools of its own and ended if it has any. Codex still lists some tools,
    but what runs them is switched off and it's ended when it reports using one. On macOS the system also
    keeps both out of your home folder (except their own). Elsewhere Codex has to be allowed first.
  - Codex with its API key in the environment (`OPENAI_API_KEY` or `CODEX_API_KEY`) rather than saved with
    `codex login --with-api-key`: Settings > AI says it runs "with the API key from the environment", and that key
    (only those two) is passed on to Codex, as Codex itself would read it. Nothing else Kubedog starts gets it.
  - *Settings > AI* decides what may be sent where (facts, log lines, values; this computer, your server,
    cloud; every AI carries the marker of its place), stand-ins for names, and per cluster which AI or never, with a model of its own
    for that cluster if you want (it goes before the AI's usual model; two clusters with different models can't
    be in one question; where the model runs still decides what may be sent). Before the first
    question about a
    cluster goes to a cloud, you see what will be sent, and nothing goes until you say yes. That yes holds for the
    kinds of things you saw (state only, log lines, values, real names instead of stand-ins): when a later
    question would send a kind that wasn't in it, you're asked again, and told what's new. It's kept until
    Kubedog closes. With the chat hidden, a line at the top of the window says it waits; the yes is given
    where the text is shown. Ollama's cloud models count as cloud.
  - What looks like a secret is taken out (a filter can miss things); secret values are never read for it.
  - Characters nobody sees are taken out too: zero-width ones, marks that turn the direction of text, and "tag"
    letters, with which a log line or a name could carry orders for the AI that you can't read. "What will be
    sent" says how many were taken out ("3 hidden characters taken out"). The same holds for messages to channels.
    Keys are in the system's keychain. Kubedog doesn't keep conversations, and asks
    Claude Code and Codex not to.
- **Ai Agent** (the second tab of the Incident Room, with "1 new" when there's a new case). It
  belongs to the Incident Room: with that one Off in Settings > Superpowers, the tab isn't there and
  nothing is watched or sent.
  - *The Ai-health-agent* (off by default, per cluster: Off, Watch, or Watch and let AI investigate) watches
    workloads, nodes and volumes with Kubedog's own rules, from lists that are read anyway, and opens a case for
    what stays broken. If you let it, AI investigates new cases by itself, at most a few an hour; then facts go
    out without asking each time.
  - At the top: what is ("2 open cases"), which clusters are watched and how many messages went out in the last
    24 hours. Then a row per open cluster: the switch, the last look, its open cases, the channels it reports to,
    and its **name in reports** (see below).
  - *Cases:* a card per case, with where it was reported and when, or why it wasn't, and **Send again**.
  - *What it did:* every step, newest first: began watching, opened a case, AI investigated, sent, not sent (and
    why), held back, solved. Chips to show only some of them, the last 500 lines, and **Copy as text**.
  - *Investigations:* one list of every look the AI took at a case by itself, newest first: running, answered,
    couldn't (and why), or not looked at (and why: old problem, went away first, AI off, waits its turn), with how
    long it took and which AI did it. A click goes to what the case is about. "Not known" where a time or the AI
    isn't known. Kept while Kubedog is open.
  - *Ask about the cases:* a rounded box in the middle of the bottom of the page, on every tab, three lines high.
    At its bottom right it names the AI that will answer, with its model to choose (the same choice as in the
    chat's panel and Settings > AI, kept for the next questions too), and the button to send. A question typed there goes to the AI chat
    (the panel on the right opens with the answer), the same way and under the same rules as one asked in the panel:
    what may be sent where, the look at what will be sent before a first question goes to a cloud, look-ups. With it
    go which open clusters are watched and how, the cases (open ones first, with since when, the likely cause and
    whether AI investigated them) and the last steps of What it did, in Kubedog's own words. Which channel a message
    went to and why one didn't go stay out, and so does an earlier AI answer about a case. The AI only answers: it
    changes nothing. With AI off, the box is a line pointing to Settings > AI.
  - *Channels:* where reports go. There is none until you add one, and no address is filled in for you.
    - **Slack** and **Mattermost**: an incoming webhook's address. **Webhook**: plain JSON to an https address of
      your own, with a header for a token if it needs one. **Email**: your mail server, always with TLS (STARTTLS or
      TLS from the start), with a login if it needs one. **Microsoft Teams**: a Workflows address (the older
      "connector" webhooks aren't supported). **Telegram**: a bot's token and a chat's id. **Discord**: a webhook's
      address.
    - **Signal** has no service to send to: it only works through a bridge you run yourself
      (signal-cli-rest-api) with a phone number registered to it; Kubedog sends to the bridge and doesn't install
      it. **WhatsApp** needs a WhatsApp Business account at Meta and a message template Meta approved beforehand (the
      words are fixed, only the names are filled in), and Meta may charge per message. The form says so.
    - Per channel: a name, the address or key, which clusters (all watched, or chosen), which problems, whether
      to tell when one is solved, which namespaces and names, and at most how many messages an hour (10 to start with; the rest become one line,
      "4 more problems"; a "more problems" line that couldn't go keeps its count for the next one, but one that may
      have arrived doesn't, so no problem is counted twice). **Try it with a
      made-up problem** sends one message about deployment web in shop; it's offered only for a saved channel that
      is on, and a try isn't counted in the hour's limit or among the messages sent. The first time a channel is
      saved, the exact message is shown before anything goes out. Removing a channel takes its address or key out of
      the keychain; when the keychain refuses, the channel stays and the page says so.
    - **Which problems** (one of three, the form says what each takes in, from Kubedog's own verdicts):
      *Critical only*: what's broken (a workload with no pod ready, a rollout stuck past its deadline, pods that
      can't be made, a DaemonSet ready on no node, a node not ready, a volume claim whose volume is lost).
      *Critical and availability*: that, and what runs short (fewer pods or DaemonSet nodes ready than wanted, a
      rollout with no pod ready yet, a volume claim waiting for its volume). *Everything*: also nodes under pressure
      or with scheduling off, paused rollouts, things stuck terminating, claims in a phase Kubedog doesn't know.
      Channels from before these choices keep sending what they sent (one that told only about "not quite right"
      shows that as a fourth choice until another is picked).
    - **Namespaces** and **Names**: words with `*` for any letters and `!` in front to leave out (`team-*, !kube-*`,
      `!*-canary`); empty is all. Names are of what's broken (a workload, a node, a volume claim). A node has no
      namespace: it isn't sent once namespaces are listed. A case that falls outside goes nowhere; its card on the
      Cases tab counts only the channels it goes to. A problem that was sent always gets its "solved".
    - The address (whoever has a Slack webhook's address can post), tokens and mail passwords go in the system's
      keychain, bound to the host they were typed for, and are forgotten when it changes. They're never shown
      again. Addresses are checked per kind (Slack's must be on hooks.slack.com, Discord's on discord.com) and may
      hold no user name or password. HTTPS only, certificates always checked, no redirects; plain `http://` only to
      127.0.0.1 (a Signal bridge on this computer). A server of your own (Mattermost, Webhook, Signal's bridge,
      Email) can be checked against the shared certificate authorities of Settings, when its form says so: for a
      web address only those are then trusted (as for Grafana), for mail they're added to this computer's own. A
      known cloud is reached the way this computer reaches the internet (a proxy from the environment); a server of
      your own is asked directly. Each try waits at most 15 seconds, a Signal bridge 60 (it can start Java for every
      message). A message is tried three times at most in all, and again only when it can't have arrived: the name
      wasn't found, nothing answered, or the service said no for now (too many messages, or trouble on its side). A
      message that was sent but got no answer in time isn't sent again, so nobody gets it twice. A wait the service
      asks for (`Retry-After`) is obeyed: up to 30 seconds the message waits and is tried again; a longer one (up to
      a day) is kept: until it's over, new problems for that channel are held for a later "more problems" line,
      and a "solved" or a try isn't sent. Switching the Incident Room or the
      channel off, removing it, or Air-gapped coming on stops a message that is still waiting to be tried again.
      When a message reaches some of its recipients (WhatsApp's numbers) and not the rest, it counts as sent and the
      log says who didn't get it.
    - A webhook's token is the whole value of its header, as typed (nothing like "Bearer " is added). A Telegram
      token looks like `123456:ABC-DEF…`. The WhatsApp form shows the template's text to have Meta approve.
    - A channel from a settings file comes without its secret and without who gets the messages; its row says
      what it needs again ("needs its address and who gets its messages again") and it sends nothing until then.
  - *When a message goes:* when Kubedog has named a likely cause, or a minute after the case opened, whichever is
    first ("no clear cause yet"). Not for what was broken already when watching began, also for a kind of list that
    couldn't be read at first. After the Incident Room was off, or the demo shown, what is open is a first look
    again: not sent by itself (its card says why, and "Send again" sends it). The AI still investigates such a case,
    and it stays new on the page. "Solved" only for a case that was reported. Nothing is sent in a screenshot or with demo data.
    The state line is Kubedog's own words; anything else in it (text someone wrote into a status) goes as "see
    Kubedog". A volume claim in a phase Kubedog doesn't know says so, with its phase underneath.
  - *What a message holds*, the same few lines in every channel's own shape:
    `Kubedog · shop-prod · problem` / `Deployment web in shop: 0/3 pods ready` / `Likely cause: it runs out of
    memory` / `Since 10:31 UTC · seen by Kubedog's own rules · open Kubedog > Ai Agent for more`, and later
    `… · solved`, "is fine again, after 34 minutes", or `… · 4 more problems`, "More than 10 messages this hour, so
    the rest are in Kubedog > Ai Agent". Times are in UTC, as everywhere in Kubedog, and say so; one from another day
    than the message has its date in front. The cluster goes by the short name you type for it on the page, never by
    its context's name (which
    can hold its address and your account); until a cluster has one, nothing is sent for it and the page says so.
    The page refuses a name that is the context's own name, or that looks like a host or an IP address
    (`shop.example.com`, `192.0.2.10`), and says why.
    The kind, namespace and name of what's broken go as they are, to whoever reads that channel: the stand-ins for
    names from Settings > AI don't apply. The cause is one of Kubedog's own fixed sentences; one that would carry
    text from an event or a log is sent as "see Kubedog". Everything goes through the filter for secrets.
  - *Never sent:* log lines, values, events' text, YAML, secrets, or what the AI found.
  - *Limits, said on the page:* it only watches while Kubedog is open on this computer. Two people who watch the
    same cluster with the same channel send the same message twice. Cases and what it did are forgotten when
    Kubedog closes: a problem reported before a restart never gets its "solved", and if it's still there after the
    restart it counts as old and isn't reported again.
- **OpenShift:** updates (what's offered, known risks, what's in the way, old APIs still used and by whom),
  cluster operators, installed operators and what waits for approval, machine pools and machines, certificate
  requests, routers, and security: apps whose constraint (SCC) gives more rights than they ask for. The software catalog: operators to search and
  filter, what's installed, channels, what to watch out for, and the YAML to install one (to copy; Kubedog
  doesn't install); templates, images and Helm repositories. Reading only.
- **Proxmox (optional):** hosts, virtual machines and containers, storage, tasks and high availability of
  Proxmox VE; what's wrong or could go wrong; which Kubernetes node runs on which host, what goes when a host
  goes, and workloads with all pods on one host. Reading only, with an API token (role PVEAuditor). The
  certificate is always checked (your own authority can be added); the token's secret is kept in memory, or
  in the system's keychain if you tick it. Set up in Settings > Superpowers.
- **Lists:** a click on a name opens it; the rest of the row is for ticking (⌘, ⇧) and its menu.
- **Right click** on a row of a list: open it, logs, shell, port forward, YAML, events; for a pod also restart
  or open its deployment (stateful set, daemon set) and open its node; restart, scale, resize (a volume claim), cordon or drain where that fits;
  copy its name; delete. With several ticked, also what can be done with all of them. Changes go through the lock.
- **Protection:** a cluster starts with changes allowed, and every change still asks before it's done, saying what
  will happen. Settings > Clusters can have one, or all, start protected, and the lock protects one for the session:
  a protected cluster refuses changes until they're allowed with its lock. (Until 2026-11-29 every cluster started
  protected; a cluster that was set to start with changes allowed still does, and the others now do too.)
- **Favorites:** a star on every page of the sidebar (shown under the mouse) puts it in Favorites at the top, and dragging
  a favorite moves it (the order is kept; Escape during the drag puts it back); starred
  namespaces are first in the namespace menu and starred on the Namespaces page.
- **A login that has ended is said, and OpenShift's can be renewed from Kubedog:** when a cluster answers that you
  aren't logged in any more, a card above the page says so, with a row per cluster. For a login made with `oc login`, a
  **Log in** button runs `oc login --web` for that cluster's address: your browser opens for the sign-in, and `oc` saves
  the new login in your kubeconfig file and makes that cluster the current one for your terminals, as it always does.
  Kubedog then asks the cluster whether the login works, says so when the sign-in was for another user, and reads
  everything again. Kubedog never sees a password. It needs `oc` on the computer (the card says so when it's missing);
  with the whole app in WSL, the card gives the line to run in the Linux instead. Other kinds of login only get the
  notice. The card can be put away with "Not now".
- **Settings > About** shows the installed version, platform, tool locations and settings file. In both normal and air-gapped modes, open or copy links to the Kubedog website, source code, issue tracker, license, third-party credits and EagletLabs projects Fileflop and Transflop.
- **Homebrew** installs from `eagletlabs/tap` and existing installations from `pezzking/tap` get the same updates until they move to the new tap (below). Kubedog checks releases by GitHub repository ID so a change of owner does not interrupt update notices.
- **A newer version is told, and installed only after a click** (Settings > About): at every start and every four hours Kubedog asks github.com which version is
  the newest; nothing about you or your clusters is sent. When yours is older, the top bar says so, and Settings > About
  gives the Homebrew line to run or opens the download page. Where Homebrew installed Kubedog, an **Update with
  Homebrew** button does it for you after a click: Homebrew reads its lists, updates Kubedog and nothing else, what it
  says is shown, and a **Restart Kubedog** button starts the new one. One version can be skipped and the look can be switched
  off. After a look that couldn't reach GitHub, Kubedog waits a day before the next. On a Mac, **Check for
  Updates…** in the Kubedog menu looks at once and opens Settings > About with the answer.
  - **Restart to update:** where Homebrew installed Kubedog (on a Mac or on Linux, from `eagletlabs/tap` or
    `pezzking/tap`), it gets a newer version ready in the background: `brew update`, which updates Homebrew itself and
    the lists of all its taps as it always does, and `brew fetch`, which downloads Kubedog. No Kubedog is installed,
    removed or moved to another tap by that. The top bar then shows **Restart to update** with the version, in a bright
    color that pulses for ten seconds and then stays still. One click installs it and starts Kubedog again when that
    went well; when it didn't, Kubedog stays open and says so, and Settings > About has the line for a terminal. This
    happens once per version, not at every start. When the download can't be had, the top bar says that the version is
    available, Settings > About says what went wrong, and **Update with Homebrew** there does it all. Switching the look
    for new versions off, or Air-gapped on, stops this too. A skipped version isn't downloaded.
  - **From the old tap to the new one:** the same button moves what Homebrew installed from `pezzking/tap` (the app
    `kubedog-app`, the program `kubedog`, or both) to `eagletlabs/tap`, and says so. Homebrew is asked what comes from
    where; what is on the new tap already is only updated. First the new tap is added, Kubedog in it is trusted (Homebrew
    6 and later ask for that) and the new version is downloaded. Only then is the old one removed and the new one
    installed right after it, one at a time, also when Kubedog is closed meanwhile. Settings stay, and so does the old
    tap itself. Without the new tap or its download nothing is removed, and Kubedog is updated from the old tap. If
    the new one can't be installed after the old one is removed (it's tried twice), Settings > About says what is
    missing, with the line to run in a terminal.
  - **The newest version from the old tap** (Homebrew upgraded it by itself, say): without a newer version to install,
    the top bar offers **Restart to move to the new tap**, and its tip says that it isn't a new version. Only for the
    app: the program alone moves with its next version. **Don't remind me of the move** in Settings > About puts it
    away for this version.
  - **The program with the app:** with both from the new tap, the button updates the program `kubedog` right after the
    app. A pinned one stays as it is; when its update fails, Settings > About says so, with the line for a terminal.
  - **What doesn't move:** something pinned in Homebrew; an app that is no longer where Homebrew put it, or that runs from
    somewhere else (also macOS's temporary place for downloaded apps); and the program when its update from the old tap
    first doesn't end well or brings no newer version, because only such an update shows that Homebrew can install it
    on this computer. Settings > About names what stayed and why, and **Restart Kubedog**
    is there when the Kubedog that runs was replaced.
  - **What's new, before updating:** Settings > About shows the release notes of the newer version (headings, bullets
    and text; links aren't opened and pictures aren't loaded). They come in the same answer from GitHub, so nothing
    more is asked. **Versions in between** asks github.com once, on the click, for the notes of the versions between
    yours and the newest, each folded.
- **kubectl cache, on or off** (Settings > General > Refresh, with the other choices about how clusters are read; on to start with): kubectl remembers what each cluster offers in a few hundred small
  files under `.kube/cache` in your home folder and writes them again every few hours, which a strict security agent
  can take for something else. With the cache off, the kubectl that Kubedog starts writes none and asks the cluster
  for all of it each time it asks for something by name (secrets, usage, one object, logs): through a slow proxy
  that is seconds per read, and a read can fail on it. Lists are read by their address and don't need it. kubectl in a terminal, and Helm, are left as they are.
- **Star us on GitHub** uses the signed-in GitHub CLI account on github.com when you click. If that
  fails, the project opens in your browser so you can star it there. With automatic version checks on
  (Settings > About), Kubedog also uses `gh` to check once per session whether you already starred the
  project. A confirmed star hides the button on this installation. No cluster information goes to GitHub.
  The button is hidden in narrow windows. Air-gapped mode disables both the button and the check.
- **Air-gapped** (Settings > About): a switch that makes Kubedog never ask the internet by itself: it doesn't
  look for a new version. Kubedog switches it on by itself after three looks, a day apart, in which
  github.com couldn't be reached, and says so there; **Look now** tries once more, and an answer switches it off again. An installation can fix it
  on: the Windows installer has a tick for it (or `/AIRGAPPED` on its command line, with `/S` for no questions), which
  puts an empty file named `airgapped` next to the program; `KUBEDOG_AIRGAPPED=1` does the same anywhere. Then the
  switch can't be turned off in the app. A settings file can switch it on, never off. What you set up yourself (AI,
  Grafana, Proxmox, Elasticsearch) still goes where you point it.
  - It also limits the **Ai Agent's channels** to Slack, Mattermost and Email: only those are
    offered and sent to. A channel of another kind made earlier is kept, with its settings,
    but nothing is sent to it ("Paused: Air-gapped is on"); switching Air-gapped off brings it back.
  - The same holds when Kubedog switched Air-gapped on by itself. Then the top bar says so ("Air-gapped switched on
    by itself: 1 channel is paused", a click leads to the channels and puts the note away) and Settings > About
    says it too. Channels that are switched off aren't counted, there or on the Channels tab, where they show as off.
    A form for a new channel of another kind that was open when Air-gapped came on doesn't save.
- **On Windows the programs that came with Kubedog go first**: the installer brings a recent kubectl, Helm and the
  `kubectl cnpg` plugin, and Kubedog uses them by their place next to itself, even when older ones are on the PATH (an
  old kubectl can miss what Kubedog uses: before 1.34 it drops the path of a proxy's address, such as Rancher's, from
  reads by path). One unticked while installing: the computer's own is used (for kubectl, or `oc`). Terminals keep
  the computer's own.
- **Tools installed with mise are found**: `kubectl`, `oc`, `helm`, kubectl's plugins and the AI programs (Claude
  Code, Codex). mise puts its programs on the PATH only inside a shell, which an app started from the Dock or the
  Start menu isn't in, so Kubedog looks in mise's own folder: per tool the version mise calls the latest, and the
  program itself rather than mise's stand-in for it.
- **Settings as a file** (Settings > General): everything from Settings written to one file, the namespaces listed per
  cluster included, and read in again on another computer or after a reinstall. No password or key is in it. What a
  file never changes: your kubeconfig files (they go along by where they are, and are added when they're there),
  your logins, and AI stays off unless it's on already. Protection goes along, but a file only adds to it: a cluster
  protected here stays protected. You're shown what
  the file holds and asked before anything changes.
  - It doesn't hold the person: their home folder is written as `%USERPROFILE%`, and their user name, wherever it
    stands as a word of its own (a folder, a context's name such as `shop/api:6443/<name>`, a login), as `%USERNAME%`
    (`~` and `$USER` on a Mac or Linux). Read in, those become the home folder and user name of whoever reads it, so
    one file serves a whole team. A name that only holds the user name (`dev1-test`) stays as it is.
  - The Ai Agent's channels go along without their secrets (addresses, tokens, passwords: those are in the
    keychain), without who gets the messages (mail addresses, phone numbers, chat ids) and with only the host they
    go to; a channel named by a mail address or a phone number, or with one in its name ("On call +1 555 0100"), goes
    by its kind instead. The short names of
    clusters for reports go along as they are.
  - Read in, this computer's channels stay as they are. A channel from the file that isn't one of them already is
    added under a new name in the keychain, so it can't use a secret kept here or change who gets the messages of a
    channel here: it needs its address (and who gets it) again before it sends. A file from an older Kubedog,
    without channels, leaves them alone. A file with other shared certificate authorities makes this computer's
    channels that trusted the shared ones use this computer's own again (the import says how many), so a file never
    decides which certificates a kept address is sent under.
- **Settings > Sidebar:** the order of the menu on the left, by dragging or with arrows.
- **Settings > Superpowers:** Auto, On or Off for each; Off reads nothing for it. Where several pages were made one (Monitoring), the
  merged superpower is a heading and the switches of its tabs sit indented under it, with the same ids as before, so what was
  chosen earlier still holds.
- **Superpowers → Overview** shows available pages by category. Open a card or resume the last Superpower. Search reaches pages in folded groups. Categories without visible pages disappear.
  An amber dot indicates an unready pod in a supported component or S3 page. Counts use loaded Kubernetes pod conditions in the selected namespaces. Missing counts give no assurance about service health.
- Kubedog remembers sidebar expansion, starred pages in the order added, Superpower switches, the last page, the last Superpower and namespace selections by active kubeconfig context. Each combination of ticked contexts has its own layout, independent of order. Focusing one context through the namespace filter keeps the combined layout.
  Unticking a cluster can bring back the remaining combination's saved page, but the current namespace choices and list filter take precedence over its saved ones. Ticking the cluster again brings back the larger combination's saved page, namespaces and filter. Typed filters are kept only in memory.
  Existing stars and switches seed new layouts. Settings changed before connecting set defaults for future layouts. Appearance stays global.
- **Superpowers** includes tools discovered in the open clusters, including
  Monitoring, Postgres, Elasticsearch, Pulsar, S3 storage, vLLM, Dex. Needs a look, Incident Room, Ai Agent, Readiness, Security, Network (with its tabs: the Network Lab, Gateways when found, MetalLB when found), Shell
  Pod Hive, Releases and Autoscaling are always there.
  Settings > Superpowers sorts pages by **Kind** using the sidebar groups, or by **Name** from A to Z. Tab switches stay with their page. Kubedog remembers the order for each cluster or combination of clusters.
  Click **Configure** beside a component to open its settings in place. Shared certificates are at the top of Superpowers.
- **Pod Hive:** a honeycomb of pods, filled as far as each uses its memory or CPU limit (by namespace,
  workload or node), usage over time, workloads close to their limits, workloads that ask for far more
  than they use, quotas, and what your account may do. The Pods list has a button next to the filter unless Pod Hive is switched off.
- **Accounts with a few namespaces** (Rancher projects, for example): list the namespaces per cluster and
  everything that needs no cluster-wide right works: custom kinds are found without reading their
  definitions, nodes are shown as seen from your pods, Helm is read per namespace, and pages say what
  the account can't read.
- **Nodes from a Grafana (optional, per cluster; the Nodes tab of Monitoring):** for accounts that may not read nodes, and for history.
  Cards per node, what needs a look, a heat timeline up to 7 days, and a page per node. Once Grafana shows a
  cluster's nodes, the notice that your account can't list nodes is no longer shown for that cluster. Set it up in
  Settings > Superpowers > Nodes (Grafana): address, login, data source (Prometheus with node exporter figures), and your own
  certificate authority (file, paste or drop). Reads only; certificates are always checked. The password is asked
  for once per run and kept in memory only, or, with a tick, kept in the system's keychain once Grafana accepts it,
  so it isn't asked again. It is never in the settings, and a settings file doesn't carry it or say that it's kept.
  Readiness > Efficiency also asks it for the past day of each container's CPU and memory (see there).
- **Aqua Security (optional, per cluster; the Images tab of Security):** a page per namespace (or several, or all) with the containers that run,
  each image with its tag, and what a self-hosted Aqua console says about it: critical, high, medium and low
  vulnerabilities, when it was scanned, that its scan isn't finished, or "not scanned by Aqua" when Aqua doesn't have
  it. With several namespaces a table per namespace comes first; a click on one shows only its images. A click on an
  image lists its vulnerabilities, the worst first: id, severity, package, installed version and the version that fixes
  it (a CVE's link opens in the browser only when clicked). Which containers run comes from Kubedog's own pod lists,
  never from Aqua, so accounts limited to a few namespaces see only their own. Aqua is asked about an image by its
  registry (matched to Aqua's registries by their address and prefixes; an image whose registry Aqua doesn't have isn't
  asked about), name and tag, at most every 15 minutes. Set it up in Settings > Superpowers > Aqua Security: the console's
  address, a user name, your own certificate authority, the shared ones, and "keep it in the keychain", as for Grafana.
  The login is one POST that gives a token; after that only GET requests, so nothing starts a scan and nothing in Aqua
  changes. The password and the token stay in memory (the password in the keychain when ticked), only go to the
  address they were typed for, and are forgotten when it changes; a refused login isn't tried again by itself. Direct
  to the address (no proxy), certificates always checked, no redirects; plain http only to this computer. It works
  air-gapped. What Aqua says is never given to AI. The Aqua settings stay on this computer: a settings file doesn't
  carry them. Auto shows the page once a cluster has a console set up; Off reads nothing.
- **Shared certificate authorities** (Settings > Superpowers > Shared certificates): an authority of your own that signs several
  servers is added once and kept for all of Kubedog. Each Grafana, Aqua console and Proxmox uses it when "Also trust the
  shared certificate authorities" is ticked in its settings, and an Ai Agent channel to a server of your own when its
  form picks them; nothing else does. When adding a certificate for one
  server, "Trust for all of Kubedog (shared)" puts it there straight away. They travel in a settings file (they are
  certificates, not secrets). A login is asked for again when what its server trusts changes.
- **Postgres (CloudNativePG):**
  - The list starts with "Needs a look": clusters that aren't healthy or can't be restored, the worst first, each
    with why in plain words and what to do (waiting for a person, failing over, instances not ready, no standby,
    certificates running out). Every cluster says whether it can be restored: no backup store, no finished
    backup, archiving of the log of changes failing (then only the last backup can be restored), the newest
    backup late against its schedule (and why: it failed, the schedule hasn't fired, none is set), or fine.
  - A page per cluster: a live replication map, health checks, write activity and lag, instances,
    backups and the window that can be restored, addresses, databases, roles, certificates.
  - The map also shows on the pod page of each instance.
  - With the `kubectl cnpg` plugin: live state, psql (read-only while the cluster is protected),
    back up, reload, restart and switch over. Every change asks first.
- **Elasticsearch (ECK):** nodes with heap, CPU and disk, health checks (shards, disk, masters,
  copies, rejected work, licence), activity, a map of where the space goes, the biggest indices.
  The ECK operator's own licence, per cluster: its kind, when it ends (warned 30 days before), the
  resource units in use against those the licence counts, and the memory it manages, split by what
  it runs (Elasticsearch, Kibana, APM Server, Logstash...). Read from its
  `elastic-licensing` config map, found by name in whatever namespace the operator runs in (with a
  limited account, in the namespaces it may read). In **Settings → Superpowers → Elasticsearch → Configure**, set the operator
  namespace per cluster and click **Save** to read that single ConfigMap directly, even outside the
  configured namespace list. This needs permission to get the named ConfigMap. It does not require
  listing ConfigMaps or logging in to Elasticsearch. **Test connection** repeats the check and shows
  where Kubedog looked and any access errors. Clear the field and save to restore automatic discovery.
- **Autoscaling:** one line per workload for what scales it: an HPA, a KEDA scaled object (with the HPA it
  makes, shown as one) or a KEDA scaled job. In words: at its maximum, at its minimum, can't read its metric (an
  HPA's `ScalingActive` false for a metric, a metric with no reading, KEDA not ready because of its scaler, or on
  its fallback), can't scale (with why, from `AbleToScale` and the other reasons), scaled to zero, scaling up or
  down, paused (KEDA's paused annotations, with the replicas it's held at), idle, within its range, and two
  autoscalers on one workload. With the replicas now and wanted, min and max, and the metric closest to its target
  (all of them in the tip). What needs a look comes first; a click opens the HPA or the scaled object. A
  workload's own page says the same line under "Autoscaler and disruption budget" (and an HPA's page its heading).
  **Node pools against their ceiling**, read only from inside the cluster (no cloud is asked): the cluster
  autoscaler's `cluster-autoscaler-status` config map, found by name in whatever namespace it is (older plain
  text and newer YAML both read), gives per node group its min and max size, nodes ready and registered and what
  the cloud is asked for; Karpenter's NodePools give `spec.limits` against `status.resources`. Each pool says how
  far it can still grow (nodes, or CPU and memory left), "at its ceiling" as a warning, near its ceiling (90%),
  backing off after a failed scale-up (with the cloud's error when said), or no ceiling set. The autoscaler's own
  health and when it last wrote its status are said under the table (more than ten minutes ago: it may not be
  running). Without either: "No node autoscaler found". An account limited to some namespaces is told that the
  status is usually in kube-system and whether there is one isn't known. KEDA switched off: its objects aren't
  read, and the HPAs it makes say "made by KEDA". Reading only.
  - **KEDA is a tab here, not a page of its own.** With KEDA found, a strip "Autoscalers | KEDA" appears. In the
    Autoscalers tab a Triggers column names each scaler's triggers (cpu, kafka, cron ...); the tip and the
    workload's detail add what KEDA says (the scaler's error text, how many triggers are active now, when it was
    last active, the authentication it logs in with, its fallback and paused messages). The KEDA tab holds what is
    KEDA's own: a verdict (KEDA's pods, scaled objects that can't scale, authentications named and not there), its
    operator, metrics server and webhook pods with restarts and version, and the trigger authentications and cluster
    trigger authentications: where each is, where it takes its credentials from (names of secrets, environment
    variables, Vault, cloud identity; never values), and who uses it. One nothing uses is marked; one a scaler
    names that isn't there is a red row (a kind that wasn't read is never reported missing). Whether the secrets
    those authentications name exist is not checked. The old KEDA page's names still work (Needs a look,
    Cmd K, the AI, favourites, saved page, `KUBEDOG_SHOT_PAGE=keda` or `op:keda`) and open this tab. In Settings >
    Superpowers the `keda` switch stays, shown indented under Autoscaling; Off hides the tab and nothing of KEDA is read.
- **Releases:** per deployment, stateful set and daemon set: the image it runs, when its revision rolled out
  (from its replica sets or controller revisions; "rolling out", "stopped" with why, or "paused" while it isn't
  done), the image before it, what manages it (a Flux Kustomization or Helm release, an Argo CD app, a Helm
  release, an operator that owns it, or none found, from the marks those tools leave on what they apply), and a
  Git commit when something says one: an image tag that is a commit (`sha-1a2b3c4`), the change cause,
  `org.opencontainers.image.revision` and similar annotations, or the commit Argo CD synced or Flux applied. The
  commit is a link when its repository is known and on GitHub, GitLab, Bitbucket, Gitea, Codeberg or Azure DevOps;
  it opens in the browser only on a click, and nothing is asked to check it. What's stopped or rolling out comes
  first, then the newest. Lists that couldn't be read, and namespaces not read, are said above the table. The
  "managed by" cell says the state of the Argo CD app or Flux Kustomization or Helm release (synced, out of sync,
  degraded, failing, suspended); the ones to look at are listed above the table with why and what to do, one
  line per manager. "Changed in the last day" lists what rolled out since yesterday with the image tags before
  and after. Reading only.
- **Backups (Velero, Kasten):** reading only. "Failed, paused or late" lists, the worst first, failed backups
  (the newest per schedule, until a later one is good), unavailable storage locations, paused or quiet schedules
  and Kasten actions that failed, each with why in plain words (credentials, bucket, certificate, network, time
  limit, snapshot, full store, no location profile) and what to do. "Disks nobody backs up" lists, in red, the
  namespaces that have claims but that no Velero schedule or Kasten policy takes in. "What's covered" has per
  namespace the newest good backup against what is set to make the next (a schedule's period is an average read
  from its cron line), what made it, and the claims and size.
- **Argo CD:** reading only. The front page counts apps by sync and health (a click on a figure filters the list),
  lists the ones that need a look, the worst first, each with why in plain words and what to do, and can group the
  apps by project, destination (cluster and namespace) or ApplicationSet. The ApplicationSets are listed with what
  their generators make (a list, clusters, Git folders or files, pull requests, a matrix) and what is wrong with a
  set. An app's page has why it isn't well (a failed hook, a repository Argo CD can't reach, a chart that doesn't
  render, a project that doesn't allow it, objects missing or degraded, a sync that has run too long, leftovers a
  sync without prune keeps, not compared for a day), the tree of what it made (objects, and for an app that goes to
  this cluster the pods under each workload, with their state), the current or last operation with each object's
  result, the source and the revision compared, auto-sync, self-heal and prune as set, retry policy, sync options
  and the windows of its project, and its history with Roll back. Sync and Compare again are the buttons that were
  there before. For an app that's out of sync, whether Argo CD will put it back by itself, in words: yes with self-heal on (or a newer commit in
  Git and auto-sync on), only on the next commit without self-heal, no with auto-sync off, not now while a sync
  window of its project holds it back (deny windows that are open, allow windows that aren't; windows in another
  time zone than UTC aren't judged and are named), and no when auto-sync already failed on that commit without a
  retry policy. Also said: what Git no longer has that a sync without prune leaves, and `ignoreDifferences` rules.
  App of apps: the list shows the app that makes each one, or how many apps it makes; an app's page lists its
  parent and its children with their state, a click away.
- **Flux, as a chain: where did the deploy stop?** Its sources (Git and OCI repositories, buckets, Helm
  repositories and charts) first, then Kustomizations and Helm releases in the order they wait for each
  other: by their source, their `dependsOn` and the Kustomization that applies them, numbered as steps.
  "Where it stopped" names the first broken one of each line (failed, suspended, a `dependsOn` that comes
  back to itself, or a source or dependency that isn't there) with how many wait behind it, and fix-first
  order: what fails only because of something before it is counted behind it, not named again. Next to
  each, the revision that runs and the one that was tried, when they differ (a Helm release's chart
  version from its history). With an account that reads only some namespaces, what waits for something
  outside them is said as "can't see", never as missing; a kind it may not read is named as not in the
  chain. Flux's other kinds (alerts, providers...) are a click away. Reading only.
- **Flagger (canaries):** per canary where it is (analysing, waiting to promote, promoted, rolled back),
  how much traffic has moved to the new version (`30% on the new version, up to 50% by 10%`; for A/B and
  blue/green the run it's at), how many checks failed against the threshold, and which check of the
  analysis failed (a metric or a webhook, named from Flagger's own warnings on the canary), with its
  metric templates and alert providers. Reading only.
- **Pulsar:** topics with their writers and readers, waiting messages, brokers, health checks. Found by
  its pods (the Helm chart, or a standalone pod).
- **S3 storage** groups object stores running inside Kubernetes. The existing Silo switch and saved page still work.
  Ceph RADOS Gateway (including Rook), SeaweedFS S3, RustFS, Garage, NooBaa, MinIO AIStor, Zenko CloudServer, VersityGW and Cloudian HyperStore endpoints appear as pod rows with their Kubernetes state, restarts and node.
  Select a row to inspect the pod. Detection uses known images and gateway roles, so custom deployments may be missed.
  Kubedog recognizes the AIStor image path `minio/aistor/minio` and treats both `pgsty/minio` and `pgsty/silo` as Silo.
  HyperStore matches `hyperstore-s3` or `cloudian-hyperstore-s3` images, or pods named by the `app.kubernetes.io/name` label as `hyperstore` or `cloudian-hyperstore` with an S3 component, container or port. Private images can also be identified by the pod label `kubedog.io/s3-provider=cloudian-hyperstore`. Kubedog never writes labels.
  These rows never use MinIO credentials or query bucket APIs. Hosted services are outside this view.
- **Silo and MinIO** (S3 storage in the cluster; Silo is MinIO's community-kept continuation and answers the same
  way): whether it can be written to and read (its quorum), nodes and drives that don't answer, healing, how full it
  is, its buckets with size, objects and quota (largest first, near their quota marked), each pod's drives, and the
  traffic over S3. Found by pods that run a `silo` or `minio` image, also the MinIO operator's tenants. Health is
  asked without a login; sizes and buckets come from its metrics, which want a token signed with its root account.
  Kubedog finds where that account is kept from the pod's own settings, reads it only after you allow it for that
  storage, and only ever makes a five-minute token for reading the metrics with it. Where the metrics are set to
  answer without a login, none is used. Storage that only serves HTTPS can't be looked into yet.
- **Security** (one entry in the sidebar, four tabs: Findings, Access, Images, Policies): the tabs sit at the top of
  the page, in the look the Incident Room and Readiness use. A tab whose source isn't found (Auto) or is Off isn't
  shown, and with none left there's no entry. Settings > Superpowers lists the entry with `aqua` (Aqua Security) and
  `policies` (Policies: Kyverno, Gatekeeper) indented under it as the switches of their tabs; the old ids stay, so
  saved choices carry over, and `security` is the switch of Findings and Access (Off reads nothing for either). Old
  ways in still land on the right tab: Needs a look's Policies items open the Policies tab, search (⌘K) finds
  "Security: Access", "Security: Images (Aqua Security)" and "Security: Policies (Kyverno, Gatekeeper)", a saved last page
  or a star on Aqua or Policies opens that tab, and back and forward step from tab to tab.
  - **Access:** who may do what, from roles and bindings (this was Readiness > Access): "Who can… read secrets, run
    commands in pods, make pods, delete deployments, change config maps, give out roles, raise roles, act as others,
    drain nodes, do anything" with who, where, how and which objects (the cluster's own accounts are shown dimmed), and
    the other way round, "What can this one do?" for part of an account's, user's or group's name. Roles and
    bindings are read; the lists that can't be read are named.
  - **Images:** Aqua Security, below; **Policies:** the Kyverno and Gatekeeper page of the operators (see there).
  - **Findings:** what's unsafe in the clusters shown, on one page. A heading with how many findings carry a high
  risk, the namespaces by their points (the most first), **Workloads by points** (every workload whose pods have
  something unsafe, small things too, such as a mount of the node's files, a capability like NET_RAW, a missing
  memory limit; this was Readiness's Security tab, whose "Open namespaces" table is the finding "Namespaces where
  every pod may be reached"), and per kind of finding why it matters, where it is (a
  click opens the object) and **How to fix** as kubectl or YAML to copy:
  accounts bound to cluster-admin; workloads with strong rights on their node (privileged, the node's processes or
  files, capabilities like SYS_ADMIN); namespaces without a Pod Security level (not on OpenShift, where SCCs do
  that); namespaces without a network policy that refuses the rest; workloads that run as root or may; ingresses
  without TLS; services open to outside (LoadBalancer, NodePort); images without a fixed version; pods that carry
  the default account's token; secrets passed as variables. Everything comes from lists Kubedog reads anyway
  (pods, namespaces, network policies, services, ingresses, cluster role bindings); no secret value is read, and
  nothing is changed from here. The cluster's own namespaces (`kube-…`, `openshift…`) and namespaces without
  running pods are left out; a list that can't be read is named, and nothing is said about it. Not looked at:
  known vulnerabilities of images, the nodes themselves, results of scanners in the cluster. Off in Settings >
  Superpowers reads nothing for it.
- **vLLM** (servers for large language models):
  - **Front page:** a summary (servers and how they stand, requests running and waiting, tokens a second, GPUs
    held) and a card for every model server: its name, a state (Serving, Near its limit, Over its limit, Idle,
    Starting, Waiting for a GPU, Partly down, Broken) as the colour of its edge, the model, pods ready, GPUs held
    and their kind (from the nodes' `nvidia.com/gpu.product` label, "2 × A100 80GB") and the vLLM version (the
    tag of its image), three live figures with small charts (requests running and waiting, tokens a second, time
    to the first token) and a KV cache bar. A server that isn't asked (see below), is starting, can't be placed or
    is broken says where it stands instead, with what to do. A click opens it.
  - **A model's page:** first a verdict in plain words, such as "Serving 14 requests, 3 waiting, cache 82% full:
    near its limit", why, and what to do (waiting with a full cache: another replica, or a lower
    `--max-num-seqs`, a higher `--gpu-memory-utilization`, a lower `--max-model-len`; requests paused to make room
    lately: more cache or more GPUs; waiting while the cache has room: `--max-num-seqs` or a replica; a slow first
    token: prefix caching). While it starts, how far it has come (downloading, loading the weights "3 of 8 files",
    compiling, CUDA graphs) from the log. Then **Load**: requests, tokens written and read a second, KV cache
    (and how many tokens it holds), time to the first token, between tokens and for the whole answer (half
    within, 95% and 99% within; of the last five minutes when they were counted, else since it started), time
    waiting in line, prefix cache hits, and requests paused to make room, each with a chart of the readings of
    this session. **Where it runs:** a table of its pods with the node, the GPU there (kind, and how many of the
    node's are free), state, restarts, requests and cache of each pod; a click opens the pod, and a pod that can't
    be placed says why in words (the GPU superpower's reading of the scheduler). **How it's set up:** the model
    (and the weights when it's served under another name), version, GPUs a pod asks for and every argument that
    matters, each with one line of what it means here (longest request in tokens and words, share of GPU memory,
    GPUs per copy, quantization, number type, cache type, requests at once, prefix caching, chunked prefill, LoRA
    adapters by name, speculative decoding, tool calls and so on), where its Hugging Face token comes from and how
    long a pod has to start. **How it's reached:** the services in front of it with the OpenAI-style address
    inside the cluster (a click copies it), and the ingresses and routes that lead to it from outside (a click
    opens it in the browser, copies it or opens the ingress, route or service), or that it's only reached inside
    the cluster. **Around it**, only when the cluster has the kinds: KServe `InferenceService` and
    `LLMInferenceService` that run it (ready or not and why, their address, the `ServingRuntime` they name), an
    inference pool (Gateway API Inference Extension) that sends requests to its pods, and the labels llm-d and
    AIBrix put on pods; a click opens the object. Kubedog only reads these. Then the health checks.
  - **Why it doesn't start**, from the pods alone: pods that can't be placed on a node (with the GPUs each asks
    for), killed for the node's memory, an image that can't be pulled, `--tensor-parallel-size` (times the
    pipeline size) larger than the GPUs a pod asks for, an image that isn't pinned (`latest`), and a liveness
    probe that may restart it while the model still loads.
  - **After you allow it for that server ("Look inside")**: health and metrics of its ready pods (six at most)
    through a short-lived port forward, without a login. And the last 300 lines of the log of pods that aren't
    ready (two at most), looked through for fixed texts only, never a line that carries a request: out of GPU
    memory, GPU memory taken by something else, a longest input that doesn't fit the cache or is more than the
    model allows, more GPUs asked for than a pod has, a model that can't be split in that many parts, shared
    memory too small, a download Hugging Face refused (token), a full disk, a model that isn't found, an
    architecture this version doesn't know, a driver that doesn't match the image's CUDA, no GPU in the pod, NCCL
    trouble, bfloat16 on a GPU too old for it, a port in use, an unknown quantization; the matching line is shown
    with what usually helps. The progress of loading is read from the same lines (numbers only). Without being
    allowed nothing is read from a pod.
  Found by pods whose image is `vllm-openai` (or another `vllm-…` image) or whose command is `vllm serve` or the
  API server's module; a router in front of them isn't one. Old and new names of its metrics are read; what a
  version doesn't give says "not known". Prompts, answers and the API key are never read. Off in Settings >
  Superpowers reads nothing for it. For AI: which servers there are, their state word and the headings of
  Kubedog's own checks; the model's name as a value; no log line and no argument.
- **Redis and Valkey** (in-memory stores), found by their pods as well as by an operator's kinds (Opstree's Redis,
  Spotahome's RedisFailover, Redis Enterprise); both ways count, and an instance an operator made is on one card,
  not listed twice (its own object is left out of the table of the operator's objects):
  - **Found by:** a container whose image is `redis`, `valkey`, `redis-stack`, `redis-cluster`, `redis-sentinel`
    and the like (Docker Hub's, Bitnami's, a registry's copy) or whose command is `redis-server` or
    `valkey-server`; the exporter, an operator's own pod, RedisInsight and a Job's pods aren't one. Pods are
    grouped per workload into one instance: `cache-master` and `cache-replicas` are the instance `cache`, and
    so are `rfr-cache` and `rfs-cache` (Redis Failover and its sentinels).
  - **Front page:** a summary (instances and how they stand, pods ready, operations a second, memory in use) and
    a card for each instance: name, a state (Running, To look at, Partly down, Starting, Down), Redis or Valkey
    and its version (the tag of its image), the kind of setup (Standalone, "1 primary and 2 replicas, watched by
    3 sentinels", Cluster of 6; from the names of its workloads, its labels and its arguments), pods ready,
    restarts, and, when it's allowed, memory, operations a second and clients with small charts and a bar of how
    full the memory is. Else the headline of what's wrong and what to do. A click opens it. Below, the objects
    of an operator that have no card.
  - **An instance's page:** a verdict in plain words with why and what to do; **Load** (memory against
    maxmemory, operations a second, clients and blocked ones, hit rate, keys counted, evicted keys, last save),
    **Where it runs** (each pod's node, role, state, memory, clients and replication: in sync or not),
    **How it's reached** (the services that pick its pods, and a NodePort or LoadBalancer address), the health
    checks, and **How it's set up** (version, kind of setup, memory limit, maxmemory and its policy, how data is
    kept, whether a password is set, port, exporter, which operator made it).
  - **Why it's red, from the pods alone:** no pod ready or some not; can't be placed; image can't be pulled;
    keeps stopping; killed for memory ("OOMKilled", now or before) with what to do; maxmemory not below the
    memory limit, little room beyond it, or none set; no volume ("its data is lost when a pod is replaced", but
    not for a cache that has saving switched off on purpose); one or two sentinels, or fewer than three nodes in
    a cluster; no password, or open to the network without one (NodePort or LoadBalancer); an image that isn't
    pinned. **After you allow it** (the exporter next to Redis, `redis_exporter` on its port, 9121 unless said
    otherwise, without a login, through a short-lived port forward, six pods at most): memory nearly full,
    keys evicted lately, rejected connections, blocked clients, Redis down in the exporter, a replica not in sync
    or hearing little from its primary, a primary with fewer replicas than it should have, saving to disk that
    fails, no snapshot for a long time.
  - **What's never done:** Kubedog never connects to Redis, never reads a key or a value, and never reads a
    password: only whether one is set (in the arguments, in an environment variable or a secret named by one;
    the name of the secret is shown, never what's in it). A config file that is mounted isn't read, so what only
    it says is "not seen", not "off". Off in Settings > Superpowers reads nothing for it, not even the pods. For
    AI: which instances there are, their state word and the headings of Kubedog's own checks; no argument.
- **IndentiaDB**, also called IndentiaGraph (a graph database): Enterprise, Community Edition and Trial, found by their
  pods, whether its operator made them or not:
  - **Found by:** an image named `indentiadb` or `indentiagraph` (also with `-enterprise`, `-community` or `-trial`), or
    the command `indentiagraph serve`. Auto also checks known workload templates. An explicit helper command, a router
    and a Job's pods don't count. A StatefulSet, standalone ReplicaSet or Deployment
    with 0 replicas is shown as Switched off. Kubedog follows the controlling ReplicaSet to its Deployment when
    it can read that parent. Otherwise the ReplicaSet stays separate. When its pods' labels fit a Deployment that is short of
    pods, how many of that Deployment's pods are ready isn't said; what its known pods show still is. Permission belongs to one workload and
    a replacement with the same name needs its own permission. Before asking a pod, Kubedog checks its UID,
    API port, restarts and controlling workload through Kubernetes. If those reads fail, it skips the pod.
    Reconnecting, stopping access, switching IndentiaDB Off or changing the pods or their API ports clears readings
    and charts. So does a restart, or a pod that can't be asked any more (it keeps stopping, or is being deleted). A request that is under way then stops: its port forward ends and no further address is asked.
  - **Edition:** what the server says of itself, once you let Kubedog look inside; until then the name of its image
    (`indentiadb` is the Community Edition, `indentiagraph` is Enterprise), and the page says which of the two it is.
  - **Mode:** single node, HA with its number of nodes, or a cluster too small for HA. The server decides that by
    `[cluster] enabled` in its configuration, so that's read from its config map, not guessed from the number of pods.
    Invalid settings leave the mode unknown. With it: shards and copies, its own TLS, whether updates are kept at a restart, production mode, access rules in
    search and the text search engine. Only these settings are taken; no address, key or password.
  - **Front page:** a summary (instances, pods ready, modes, editions, the first licence to end) and a card for each
    instance, the worst first. Below, the operator's IndentiaGraphClusters and backup sets.
  - **An instance's page:** a verdict with why and what to do, its pods (node, restarts, leader or follower, what each
    says of itself, its volume), the services that reach it with an address for
    each API (SPARQL and Elasticsearch-compatible), and its edition, licence, version and ports.
  - **Why it's red, from the pods alone:** can't be placed (with the scheduler's words), image can't be pulled, keeps
    stopping, killed for memory, no pods, not ready, restarted in the last day, no volume, a confirmed cluster of two (no majority),
    several pods that don't form a cluster (cluster mode off, or the Community Edition), most pods of a cluster on one
    node, access rules switched off, or search writes that aren't copied to the other nodes.
  - **Why it stopped, in its own words:** a current server leaves a line with its pod when it can't start or go on, and
    the page says what it means and what to do: damaged or missing data (with the part: index, WAL, cluster log),
    a full disk, a key it can't get, a setting or licence it refuses, and so on. Only known words are read; an older
    version, or anything else, is "It keeps stopping".
  - **After you allow it** (`/_license`, `/ready` and `/metrics` of its pods, without a login, through a short-lived port
    forward, six pods at most): a trial or licence that has ended (its pods stay ready while requests are refused) or
    ends within 14 days. The earliest reported end counts, including timestamp offsets. A date alone includes
    that whole UTC day. Remaining days count down from the reading. An unknown end is shown separately from the free edition. Also shown are the reason
    a pod gives for not being ready, a full disk, and, where its metrics are open, queries a second,
    failed queries, how far a copy is behind, shards without a working copy and a cluster without a leader. Open metrics
    are a warning only when the response contains recognisable product metrics. An external access warning
    also needs a service targeting that pod's graph API. An unrecognised readiness response stays unknown.
  - **What's never done:** no query is run, nothing stored in it is read, and no key or login is used. For AI: which
    instances there are, their edition and state, and the headings of Kubedog's own checks. An instance page adds
    readiness for its own pods. Event messages and the licence holder stay out.
- **Dex** (the OpenID Connect login server, dexidp/dex):
  - **Front page:** a summary and a card for every Dex: a state (Working, To look at, Partly down, Starting,
    Down, Broken) as the colour of its edge, the issuer's address, pods ready, the version (the tag of its
    image), where it keeps its state (memory, PostgreSQL, MySQL, etcd, Kubernetes objects, SQLite) and live
    figures when its metrics are read. A click opens it.
  - **A Dex's page:** a verdict in plain words with why and what to do; what its log says (rules of Kubedog's own,
    names, addresses and tokens taken out); **How much it's used** (requests, sign-ins and tokens a minute,
    response time, failed and refused, by kind of request, with charts of the readings of this session);
    **Where it runs** (its pods); **How it's reached** (the service and the ingress or route that carries the
    issuer's address, or that it's only reached inside the cluster); **How it's set up** from its config file
    (version, ports, issuer, where it stores, whether it keeps passwords, the gRPC API, how long tokens and keys
    last), each with a line of what it means; **Who can sign in** (the connectors by kind: LDAP, GitHub, OIDC, SAML
    and so on, with what is wrong with one, such as LDAP without TLS) and **Apps that sign people in** (the
    clients, with their redirect addresses and whether they are public); **signing keys** by id only; and
    the health checks (issuer not https, nothing leads to its issuer, telemetry off, gRPC open, image not pinned,
    storage that is memory or can't be reached).
  - **Settings of Dex are read without its secrets.** The config file is read in a mini reader that drops the
    value of anything that looks like a secret (client secrets, bind passwords, password hashes, keys, tokens) as
    it parses, so none is ever held, logged, shown, pictured or given to AI; a setting that points at an
    environment variable shows the name of the variable only. A config in a ConfigMap is read after "Look
    inside". A config in a **Secret** is read only when you click "Read its settings", one key only, and
    "Forget what was read" drops what was shown.
  - **After you allow it ("Look inside")**: `/healthz` and `/metrics` of its ready pods (six at most, through a
    short-lived port forward, no login), the discovery document and the key ids when Dex isn't served with TLS, the
    count of clients, connectors and refresh tokens when Dex keeps them as Kubernetes objects (names only), and
    the last lines of the log of pods that aren't ready, looked through for fixed texts (storage, LDAP bind, TLS
    trust, issuer, config invalid, redirect, keys, port in use). Without being allowed nothing is read from a pod.
    Dex is never signed in to and no token is made.
  Found by pods whose image is `dexidp/dex` (or `bitnami/dex`) or whose command is `dex serve`. Off in Settings >
  Superpowers reads nothing for it. For AI: how many Dex there are, their state word, the headings of Kubedog's
  own checks; the issuer's host and the kinds of connectors as values; no client or connector name, no log line.
- Elasticsearch and Pulsar are read with the login in their own secret, after you allow it per
  cluster. The login is read again for every refresh, passed to curl over a pipe, never shown or
  saved, and only used for GET requests through a short-lived port forward.
- **Namespaces:** tick several in the namespace menu to see them together (with a search box). The Argo CD
  page keeps a namespace of its own (where the applications usually are, such as `argocd`): going there brings
  back the one last chosen there, and leaving brings back the one the other pages had. Both are kept when
  Kubedog closes. A superpower page (MetalLB, Kafka, Postgres, ...) opened with a namespace picked that holds
  none of its things picks the namespaces that do, once its lists are read, and says so in a short message:
  "Nothing of MetalLB in shop: showing metallb-system, where it is". More than four such namespaces: All
  namespaces. Leaving the page brings back the earlier choice, unless you picked another one there. Nothing more
  is read for it: the pages already read their things in every namespace your account can see.
- **Search (⌘K):** pages and every object read so far, across clusters. Secrets are found once the
  Secrets page has been opened: search doesn't read them by itself.
- **References, labels and annotations** in one table of three columns on every Overview: what an object
  belongs to, uses and is used by (as links), and its labels and annotations (a click copies, long ones
  open).
- **Every object's page** starts with its health in a sentence, its conditions and the facts an admin
  looks for, then what matters for its kind:
  - **Deployments, StatefulSets, DaemonSets, ReplicaSets, Jobs, CronJobs:** a live map (ingresses and
    routes, services, one tank per pod, configuration, secrets, disks), rollout status and strategy,
    pod placement over nodes, autoscaler and disruption budget, usage against requests and limits,
    containers and pods; tabs for Containers, Environment and Scheduling. Run now and Suspend for
    cron jobs, Pause and Resume rollout for deployments.
  - **CronJobs say how the last run went**, in a "Last Run" column of the list and as the heading of a cron job's
    page: Succeeded, Didn't succeed (with when one last did), Running, Suspended, Not run yet, or **Missed its
    time**: by its schedule a run was due (more than three minutes ago) and no job was started for it, with when
    it was due, when one was last started, and the usual causes. The schedule is read in UTC; for a cron job with
    a time zone of its own, or a schedule rarer than once in two days, "missed" isn't said.
  - **Services, Ingresses, NetworkPolicies:** endpoints and where traffic goes, backends with their
    readiness, policy rules in words with the pods they select.
  - **The rest:** who uses a config map, secret, account or claim; autoscaler metrics; quota use;
    role rules with the risky ones marked and who they're bound to; namespaces with their workloads;
    storage classes with their claims; webhooks, leases, budgets and custom resources.
- **Revisions** of Deployments, StatefulSets and DaemonSets: the rollout history with rolling back to a revision.
- **Extra kinds:** Priority Classes, Runtime Classes, Mutating and Validating Webhooks, and
  Certificate Signing Requests.
- **Actions:** scale, restart, delete, cordon, drain, port forward, shell, and Helm uninstall.
  - **More room for a volume claim:** **Resize** on a claim's page and in its row's right-click menu. It says what
    the claim asks for now (and how full it is, when that's known), suggests +25%, +50% and ×2 (rounded up to whole
    Gi), or you type a size with its unit (`20Gi`). Only a bigger size is taken: a volume can't shrink. When the
    storage class doesn't allow volumes to grow, it says so and doesn't ask; when that isn't known, it says so too.
    Like every change it goes through the lock, and the button says what will be asked ("Ask for 15Gi").
  - **Several at once:** in every list, custom resources too (not nodes, namespaces, definitions, events and the
    cluster's own volume bookkeeping): the boxes left of a row, ⌘-click, ⇧-click for a range, ⌘A for all that's shown.
    Delete, or restart for workloads. One confirmation says what happens: what's made again, what goes down, what
    still uses them, whether data is lost. Each row also has the icons.
  - **Scale several at once:** deployments, stateful sets and replica sets: Scale… in the bar of what's ticked or
    "Scale all 3…" in the right-click menu. One dialog lists the replicas each has now and takes one number for all
    (it starts at the highest they have; at 0 it says none of their pods run). The dialog is the confirmation, behind
    the lock as for one. A picture: `KUBEDOG_SHOT_SCALEMANY=1` with `KUBEDOG_SHOT_PICK=name,name`.
  - A cluster can be **protected** (its lock, or from the start in Settings > Clusters): then changes are refused
    until they're allowed for the session.
  - Every change asks for confirmation first.
- **Shells:** a built-in terminal docked at the bottom (⌘J), or your terminal app.
  - The terminal starts at 40% of the window height. Drag the divider to adjust it.
    Each tab has its own × button inside it.
  - Every shell opened there is a tab. A right-click on a tab: **Close**, **Close all others**, **Close all**, and
    **Side by side (up to 4)**: the shown one and the ones before it next to each other, each with its name; typing
    goes to the one clicked, which is framed. **One at a time** (in the menu and at the right of the tabs) goes
    back. Tabs that don't fit scroll sideways. Closing ends the shell, as the × does.
- **Clusters on AWS (EKS) and Google Cloud (GKE), without their programs** (Settings > Clusters, and the start
  page): sign in, see your clusters by name, tick the ones you want. No `aws`, `gcloud` or helper program is needed.
  - **AWS:** a profile of `~/.aws` (keys, or "act as this role" through another profile; read only, and read again
    whenever a token is needed), AWS's sign-in in the browser (IAM Identity Center: Kubedog shows a code and opens
    AWS's page; then you choose the account and the role), or access keys you type. You name the regions to look in.
  - **Google Cloud:** gcloud's saved login on this computer (read only), or a service account's key file (read
    once, then kept in the keychain). You choose or type the project. "Sign in with Google" in the browser isn't
    offered: Google has to approve Kubedog for that first.
  - **How it works:** the clusters go into a kubeconfig file of Kubedog's own, in which Kubedog itself is kubectl's
    login helper (`kubedog --cluster-token …`: it prints a token and does nothing else). So the same file works in
    your terminal. The file holds no secret; logins are in the system's keychain, and leave it when the last
    cluster that uses them is taken out.
  - **What it asks:** only AWS's and Google's own addresses, over HTTPS with certificates checked, to sign in, list
    and describe clusters. Nothing is made or changed in a cloud. Not offered while Air-gapped is on, in the demo,
    or when Kubedog works through a Linux in WSL. A cluster whose cloud login ended gets **Sign in again**.
  - Clusters that are already in a kubeconfig file with `aws` or `gcloud` as their helper work as before.
- **What changed** (the bell at the top, there once something happened): one list, newest first, of what
  changed while Kubedog was open: a new problem the Ai Agent opened a case for, or one that's solved; a login that
  ended, or is back; a cluster that stopped answering, or answers again; a list that can't be followed and is read
  every few seconds instead; a newer Kubedog. Only changes: something that stays wrong is said once, and what a
  cluster shows when you open it isn't a change. A cluster that refuses (no rights) isn't "stopped answering". A
  click on a line goes to what it's about; a dot on the bell says there's something new. Made from what Kubedog
  already knows (nothing is read for it), kept for the last 200 lines until Kubedog closes, never given to an AI
  or a channel.
- **Doctor** (Settings > Doctor): a check of what Kubedog needs to work, with what to do next to each thing that
  isn't right. On this computer: kubectl (where it is, its version, how long it takes to start), helm and `oc`,
  whether each kubeconfig file opens and how many clusters it gave, the settings file, the system's keychain, and a
  proxy named in the environment (its host only). For each open cluster: whether it answers and how fast, whether
  its login has ended, whether kubectl is more than one version from the cluster's (older: a warning; newer: a note, since that's usually fine), and what your account may not
  read there (as the cluster said before; nothing new is asked). With AI on, which AI programs were found. What's
  wrong comes first. It only reads; clusters that aren't open aren't asked; nothing it finds is saved, sent, or
  given to an AI. It can't say when a login will end.
- **Dashboards:** cluster and workloads overviews, a Service Map, and storage usage per volume claim.
  - **Loose ends** on the storage usage page: claims that never got a volume (with why, where it's known: the
    storage class doesn't exist, there's no default class, or the class waits for a pod to use the claim), claims
    whose volume is gone, and volumes no claim holds (kept after their claim was deleted, cleaning up failed, or
    free to be claimed). One list, worst first; a click opens the claim or the volume. What your account can't
    read is named instead of shown as "none".
- **Comfort:**
  - New installations start with the Dark theme, Blue accent and Inter at size 16. Upgrades keep your appearance settings.
  - Back and Forward as in a browser: ⌘[ ⌘] or ⌘← ⌘→ (Alt+← Alt+→ elsewhere) and the mouse's side buttons, all the same as the ← on a page;
    on a Mac also two fingers sideways on the trackpad, if the system's "Swipe between pages" is on for two fingers. A table or log that can still scroll
    that way scrolls instead, and opening a dropdown, the bell, the Why panel or a YAML editor cancels the swipe;
  - picks up where you left off (clusters, page, namespace, zoom, window size);
  - themes Auto (follows the system), Dark, Light and Sand, and apart from that a colour for names,
    links and buttons: orange, blue, green, teal, purple, pink or grey;
  - five fonts (Ubuntu, Inter, IBM Plex Sans, Atkinson Hyperlegible, JetBrains Mono) and seven text sizes;
  - a macOS menu bar, "G then a letter" page shortcuts, and ⌃1–9 for cluster groups.


## Component and operator inventories

Settings → Superpowers offers Auto, On and Off per page. Auto uses the available pod list for component pages and looks for instances of installed resource kinds for operator pages. On makes a page available even without a match. Off stops reads for that page. Other pages can still use the same Kubernetes resources.

Component pages match known container image names. Renamed images can be missed and an unrelated image with the same name can match. Completed pods are excluded. Readiness, node and restart counts describe pods. They do not prove application health, replication, model availability, vault seal state or downstream cluster connectivity. Select a row to inspect the pod. No application credentials or service connections are needed.

| Page | Components |
|---|---|
| Vault & OpenBao | Vault and OpenBao |
| Data stores | Cassandra, CockroachDB, ClickHouse, Milvus and Apache Jena Fuseki. IndentiaDB has its own page. |
| Inference servers | Ollama, SGLang, Text Embeddings Inference, Triton and LMCache. vLLM retains its own page. |
| NVIDIA components | GPU Operator, Network Operator, DRA driver, Confidential Computing Manager, NIM Operator and DCGM Exporter |
| Network services | CoreDNS, ExternalDNS, Traefik, NGINX Ingress, Cilium, Envoy Gateway and Istio |
| Telemetry | OpenTelemetry Collector, Grafana, Loki, Tempo, Jaeger and kube-state-metrics |
| Runtime security | OPA, Trivy and Falco |
| Platform tools | Backstage, OpenCost and Kubecost |
| Registry & delivery | Harbor, Spegel, vCluster and Goldilocks |
| Service runtimes | Linkerd, Dapr, NATS and SPIRE |
| Rancher | Visible server or agent pods, or a server saved in Settings → Superpowers → Rancher → Configure |

Component diagnostics use the named container's status, including image pulls, startup failures, crash loops and memory terminations. Additional clues include GPU limits, PVC mounts, component roles and configured readiness probes. For unready pods, Kubedog shows the most recent recognised warning in the past 30 minutes by pod UID. It does not show the raw event message in the diagnostics column.

The Services table matches selectors to component pods in the same context and namespace. Counts cover every backend of the matched Service. An unreadable EndpointSlice list means unknown. Services publishing unready addresses are marked separately. Select a row to inspect the Service.

Vault and OpenBao show seal and active state when published as Kubernetes labels. These labels can lag behind the application. No requests are sent to the vault. When available, related operator tables show Rancher connections, database and NVIDIA resources, Cilium address pool conflicts, collector and telemetry resources, vertical scaling recommendations and Rook or NooBaa object stores. They are read only while the relevant page is open. These are separate resource lists, not inferred ownership links.

Operator pages show Kubernetes status, controller signals, age and up to two standard columns from the installed definitions. Select a row for the resource. Conditions depend on the operator version. A missing status is unknown.

- **KServe** lists inference services, LLM inference services and serving runtimes. **Inference pools** covers both inference pool API groups.
- **KubeRay** lists Ray services, clusters and jobs. **LeaderWorkerSet** lists worker groups. **Kueue** lists cluster queues, local queues and resource flavors.
- **Elastic observability** lists ECK Kibana, APM Server, Agent, Beat and Logstash resources.
- **CSI snapshots** lists snapshots, content and classes. Snapshot errors take precedence over readiness. **LINSTOR (Piraeus)** lists clusters and satellite configurations. **Trident Operator** lists orchestrators.
- **KubeVirt** lists virtual machines and instances. **Argo Rollouts** lists rollouts and analysis runs. **Knative Serving** lists services, revisions and routes.


When status fields are available, the diagnostics column distinguishes outdated observations, inactive queues, unavailable workers, failed Ray Serve applications, failed model copies, Elasticsearch association failures, paused rollouts, failed analysis metrics, intentionally stopped VMs and Knative scale-to-zero. Inference pools count matching non-terminating pods in the pool namespace using label selectors. This does not test inference requests. No new application login, control action or external network destination is involved.

### What the additional checks mean

- **Vault and data stores** group active labels by StatefulSet UID. A partial set of labels leaves the leader count uncertain. Mounted claims show binding, resizing and provisioned capacity. Recent pod events distinguish missing Secrets or ConfigMaps, attachment failures, access denials and timeouts. Event text and Secret names stay out of these summaries.
- **Rancher** separates Ready, Connected and Provisioned conditions and their transition ages. Provisioning resources refer to management clusters by explicit ID. Switching requires a unique existing context with the same HTTPS proxy prefix and exact downstream ID. Switching uses the existing kubeconfig. Fleet bundles and individual deployments report rollout counts and revision mismatches independently.
- **Serving** checks KServe pod labels, inference pool selectors and endpoint picker Services. Ray Serve reports the active RayCluster when identified. LeaderWorkerSet uses group labels to compare visible membership with requested group size. Kueue reports workload quota, admission and eviction. KAI placement and Karpenter provisioning are distinct from model readiness.
- **Storage and delivery** link source claims from snapshots and match StorageClasses by CSI provisioner for LINSTOR and Trident. KubeVirt instances and rollout ReplicaSets must match controller UID and namespace. Ceph RGW counts use Rook gateway labels. These counts do not measure backend health. Knative shows reported traffic shares.
- **Routing, policy and recovery** show Gateway programming, HTTPRoute acceptance and reference resolution, policy and Trivy summary counts, and Velero restore results separately from backups. Missing controller reports do not establish success. Only installed related kinds are requested when visiting a page.

### Connecting directly to Rancher

Open a cluster, then choose **Settings → Superpowers → Rancher → Configure**. Enter the server root, for example `https://rancher.example.com`, without the dashboard path. Saving it makes Rancher visible in Auto even if your account cannot list the server or agent pods. Off disables the connection.

Choose **Local account** for a Rancher username and password or **API token** for a bearer token. For SSO, use a token issued by Rancher. Connect signs in to the local provider when needed, then reads the clusters visible to that account from the Rancher v3 API. The Rancher page lists their names, IDs, state, Ready and Connected conditions. Refresh reads the list again. This list can include clusters outside the current Kubernetes context. It does not import kubeconfigs or change access to Kubernetes resources.

Only the address is saved locally, per context. The app checks HTTPS with the system trust store and refuses redirects. Disconnect drops the in-memory session. Forget server also removes the address. These actions do not revoke tokens on the server.

### Helpers, timings and sign-in

**Settings → Superpowers → Health (Network Lab) → Configure** has a master switch and a choice per cluster. Existing enabled clusters retain their selection.
Local helper permissions and image choices stay out of settings transfers. OpenShift keeps its own tools image by default.
Other clusters use `ghcr.io/eagletlabs/kubedog-helper` tagged with the app version. A cluster-specific image overrides the image set for all clusters. For a custom mirror without a tag, Kubedog uses the app version.
Use a fixed tag or digest when the mirror uses a different scheme.
Pod and volume helpers use the target namespace. Network tests from a namespace run in that source namespace.
Tools shells and DNS tests follow a single namespace selection for that cluster. With all or several namespaces
selected, or a selection belonging to another cluster, they use the cluster’s fallback. Node helpers, including
node-based packet captures, always use the fallback. Leave it blank to use the kubeconfig context’s namespace
(or `default` if unset). An existing shared namespace becomes the fallback for each previously enabled cluster.
Check the namespace in the confirmation before running a helper.

The DNS test creates a short-lived pod without a
service account token, asks for the addresses of kubernetes.default and requests deletion even on failure. Cleanup
lists recognised helper pods from the current pod inventory and requires confirmation for each cluster.

The following actions require an unlocked cluster and confirmation.

- **Tools shell** opens the built-in terminal using exec in a non-root pod in the configured namespace for up to 15 minutes. It has no service account token. The shell runs separately from the pod’s main process so its output does not go into the pod log. Exit to request removal. If the terminal disconnects, check Helpers for leftover pods.
- **Network Lab → Packets** uses an ephemeral container in the selected pod by default. It runs as root with all capabilities dropped except `NET_RAW`. The output travels over exec. No automatic retry with higher privileges. The explicit node option creates a privileged pod with host networking and host PID access. Capturing a host-network pod through the node covers the whole node.
- **Pod → Files** can offer a five-minute helper when `ls` is missing. It requires a reported non-root user and a private process namespace. The helper targets that container as the same user and reads through `/proc/1/root`. File previews keep the usual blurring. Folder-size scans are disabled in this mode. Runtime support and file permissions can still prevent access.
- **Claim → Overview** can measure an unused, bound filesystem claim. Kubedog checks the claim UID and pod references again, mounts it read-only and runs `df`. Attaching it can delay a workload that starts at the same time. Pending and block claims are excluded.

Separate helper pods have the label `kubedog-helper=netlab`. They require create, get, exec and delete permissions for the operation. Ephemeral containers need permission to patch `pods/ephemeralcontainers` and use exec. They stop automatically and remain listed until the original pod goes away.

For an offline cluster, verify the release checksums and load the archive for the Linux node architecture with `docker load -i <archive.tar>`. Mirror the loaded image to a registry reachable from the cluster. Set the repository and tag or digest under **Settings → Superpowers → Health (Network Lab) → Configure**. Loading an image on the desktop alone does not install it on cluster nodes.

**General → Refresh → Measure** gives a separate reading for each cluster. Copy timings omits cluster names,
addresses and error text. Missing AWS or Google executables are identified separately from expired logins.
Where native cloud login is available, the alternative opens the relevant sign-in form and waits for user input.

For AWS China, choose a local profile, keys or IAM Identity Center for that partition and enter `cn-north-1` or `cn-northwest-1`.
The EKS and STS endpoints use the AWS China suffix. Browse [Beijing endpoints](https://docs.amazonaws.cn/en_us/general/latest/gr/endpoints-Beijing.html)
and [Ningxia endpoints](https://docs.amazonaws.cn/en_us/general/latest/gr/endpoints-Ningxia.html).
The [China sign-in](https://docs.amazonaws.cn/en_us/aws/latest/userguide/iam-identity-center.html) uses its regional device and portal endpoints. Add other AWS regions separately.
AWS account and role lists and the Google project picker follow continuation tokens. A repeated token stops the read with an error.

Flux compares the full applied revision of a Kustomization against its referenced source artifact before shortening
the revision for display. A difference may be temporary during reconciliation. VPA comparisons match containers by
name in the referenced Deployment, StatefulSet or DaemonSet. NVIDIA operand counts come from the owning DaemonSet.
Exporter visibility alone supplies no GPU measurements or proof of attestation.

Inference pools list HTTPRoutes with explicit InferencePool references. The lookup preserves API group,
namespace and cluster and skips zero-weight backends. Parent status describes the whole route. A ready
endpoint picker or a ready llm-d pod does not prove that inference requests succeed.

S3 storage also shows claims mounted by server containers and Services selecting their pods.
Endpoint counts describe those Services. A bound claim only gives provisioned capacity, and a ready
gateway cannot establish replication health or free space behind it.

### Additional evidence on component pages

- Workload checks follow controller UIDs in the same context and namespace. A pod may be ready while
  its StatefulSet, Deployment or DaemonSet has fewer ready replicas than requested. Hover over the pod
  row for the full diagnosis. Missing counts remain unknown.
- Cassandra displays rack and datacenter labels. Medusa jobs show per-node progress and failures, and
  backup records compare finished nodes with the total. These records cannot prove recoverability.
  ClickHouse shows shard and replica labels. Milvus, telemetry services and service runtimes show
  component or instance labels where available.
- The GPU page lists each allocated device by claim, request, driver and pool. The existing waiting
  table explains claims without allocations. Allocation and utilisation are separate measurements.
- Network services groups explicit ExternalDNS hostname annotations on Ingresses and Services within
  each cluster. Shared declarations may be intentional. This check never queries a DNS provider.
- Registry and delivery shows current image pull failures with explicit registry hosts. Matching a
  Harbor route requires an exact Ingress host, a backend Service and a matching Harbor pod selector.
  The endpoint count describes the Service. A matching host alone does not establish a cause.

**DNS tests** in Settings → Superpowers → Health (Network Lab) → Configure use the cluster resolver or a selected running kube-dns pod
visible in the current inventory in kube-system. Each test requires confirmation and reports the
slowest DNS response time. A direct query can be blocked by network policy even if the resolver works.

**AWS web identity** supports an AWS profile with a role ARN and a signed OIDC token file directly
under `~/.aws/web-identity/`. Use an absolute path or a path beginning with `~/`. The file must be
regular, with no symlink at the file or web-identity directory. Kubedog reads it on demand, sends
the token in the HTTPS body to regional STS and does not copy it into settings. External credential
programs are never started. See the [AWS web identity API](https://docs.aws.amazon.com/STS/latest/APIReference/API_AssumeRoleWithWebIdentity.html).

Timing reports now separate time to the first row from remaining list time and show the number of
active watches per cluster. Inference pool counts are cached per namespace and selector for the
lifetime of the current pod list and reset on list updates.


### Linked diagnostics

- Inference routes show ready pods selected by each visible pool alongside parent conditions. A ready pod does not confirm a successful model request.
- Database, telemetry and NVIDIA operators show rollout counts for directly controlled Deployments, StatefulSets and DaemonSets. These links require matching controller UIDs within a cluster and namespace. Missing status remains unknown.
- The S3 view can show owning workload counts, Ceph health and cluster-wide capacity with the operator's timestamp. A gateway links to a Ceph cluster only with an explicit matching controller reference. Capacity and health belong to the cluster, not individual buckets.
- With live lists and Incident Room enabled, Deployments and StatefulSets can keep using free watch slots in the background. Foreground lists take priority within the same eight-watch limit. The regular refresh remains available when watches cannot run.
