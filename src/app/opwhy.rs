//! Why an operator's object isn't well, in plain words, and what to do about it. One set of rules for the operator
//! pages that only had printer columns and conditions (Kafka, Redis, MongoDB, RabbitMQ, Tekton, Policies, Crossplane,
//! Longhorn, MetalLB, Keycloak), and for Flux and External Secrets, which use the same rules for their messages. The
//! shape is Argo CD's (`argo::Cause`): a title, what it means, what the operator said, what to do. Nothing here draws
//! (see opwhyview.rs) and nothing here reads a cluster: it decides from objects already read.

use super::argo::{cause, Cause};
use super::detect::pod_clues;
use super::ops::{ns_of, text};
use super::work::name_of;
use super::*;

/// A rule: texts that say it (each is a part of the message in lower case; "a&b" needs both, "a&!b" a without b), the title, what it
/// means, what to do. The first rule that fits wins, so the narrow ones come first.
pub(super) type Rule = (&'static [&'static str], &'static str, &'static str, &'static str);

fn fits(hay: &str, pat: &str) -> bool {
    // "a&b" needs both; "!c" needs that it isn't there.
    pat.split('&').all(|p| match p.strip_prefix('!') {
        Some(no) => !hay.contains(no),
        None => hay.contains(p),
    })
}

// ---------- what every operator's messages have in common ----------

const COMMON: &[Rule] = &[
    (&["exceeded quota"], "The namespace is out of quota", "A resource quota in the namespace has no room for what the operator wants to make.", "Free some room or raise the quota in that namespace; the operator tries again by itself."),
    (&["admission webhook", "denied the request"], "A policy refused it", "An admission webhook (a policy engine such as Kyverno or Gatekeeper) denied what the operator tried to make.", "The message names the webhook and its rule: change the object to follow it, or ask who owns the policy."),
    (&["is forbidden", "cannot create resource", "cannot get resource", "cannot list resource", "cannot patch resource", "cannot update resource", "cannot delete resource"], "The operator isn't allowed to do that", "The cluster's RBAC refuses the operator's service account for this kind or namespace.", "Give its service account the right (a Role or ClusterRole) for what the message names, or check that its install is complete (a newer version may need more rights)."),
    (&["imagepullbackoff", "errimagepull", "failed to pull image", "pull access denied", "manifest unknown", "invalidimagename"], "An image can't be pulled", "A pod needs an image the node can't get: wrong name or tag, a registry that wants a login, or no way to reach it.", "Open the pod below: its events name the image. Check the name and tag, the pull secret, and the network to the registry."),
    (&["unschedulable", "insufficient cpu", "insufficient memory", "didn't match pod's node affinity", "untolerated taint", "nodes are available"], "A pod can't be placed on a node", "No node has room, or the right label or taint, for what the pod asks.", "Open the pod below: its events say which. Add a node, free room, or loosen the pod's requests or node rules."),
    (&["no persistent volumes available", "unbound immediate persistentvolumeclaims", "failed to provision volume", "provisioning failed", "storageclass&not found", "no storage class", "persistentvolumeclaim&not found"], "A disk can't be provided", "A volume claim has no disk behind it: no storage class that fits, or the provisioner failed.", "Open the claim it names. Check that the storage class exists and its provisioner runs, and that the cloud or storage system has room."),
    (&["x509:", "certificate signed by unknown authority", "tls: failed to verify", "certificate has expired", "certificate is not trusted"], "A certificate isn't trusted", "The server's certificate is signed by an authority this side doesn't know, has expired, or is for another name.", "Add the authority where the message points (a CA bundle), or renew the certificate at the server."),
    (&["no such host", "dial tcp", "i/o timeout", "connection refused", "no route to host", "network is unreachable", "connection reset"], "An address can't be reached", "A connection fails: DNS, a firewall or network policy, a proxy, or a server that's down.", "Test the address from a pod in the same namespace (Network Lab does that). Check network policies and that the target is running."),
    (&["context deadline exceeded", "timed out", "timeout"], "It took too long", "Something the operator waits for didn't answer or finish in time. It usually tries again.", "If it keeps happening, look at what it waits for (the pods below, the service it calls) and at the operator's own pods."),
    (&["secret&not found", "configmap&not found", "config map&not found", "couldn't find key", "could not find key", "key&not found in secret"], "A secret or config map it needs isn't there", "The object names a secret or config map (or a key in one) that doesn't exist in that namespace.", "Make it, or fix the name the message shows. Mind the namespace: it is looked for next to the object."),
    (&["already exists", "alreadyexists"], "Something with that name already exists", "The operator wants to make an object whose name is taken, by something it doesn't own.", "Delete or rename the old one, or let the operator adopt it if it supports that."),
    (&["oomkilled", "out of memory"], "It ran out of memory", "A pod went over its memory limit and was stopped.", "Raise the memory limit of that component in the object's spec; see the pod below."),
    (&["crashloopbackoff", "back-off restarting failed container"], "A pod keeps crashing", "A container starts, stops with an error, and is started again with longer waits.", "Open the pod below: its last log lines and exit code say why."),
    (&["the object has been modified", "operation cannot be fulfilled"], "Two writers collided", "Something else changed the object while the operator worked on it. The operator tries again.", "Nothing, if it is gone by the next refresh. If it stays, something else keeps editing the object (a tool, a GitOps loop)."),
    (&["is invalid", "invalid value", "unknown field", "validation failed", "strict decoding error"], "The cluster refuses it as invalid", "A field has a value the cluster or the operator doesn't accept (a typo, a wrong value, or a field this version doesn't have).", "The message names the field: fix it in the object (or in Git, if it comes from there)."),
];

// ---------- Kafka (Strimzi) ----------

const KAFKA: &[Rule] = &[
    (&["reconciliationpaused", "pause-reconciliation"], "Reconciliation is paused", "The annotation strimzi.io/pause-reconciliation is set, so the operator leaves it as it is.", "Remove the annotation (or set it to false) when the pause is over."),
    (&["exceeded timeout of", "waiting for pods", "to be ready"], "A broker didn't get ready in time", "The operator rolls pods one at a time and waits for each to be ready; one didn't make it in its time.", "Open that pod (it is named in the message): its events and log. Usual causes: no room on a node, a disk that isn't there yet, a readiness check failing, a listener without an address."),
    (&["replication factor&larger than available brokers", "invalidreplicationfactor", "not enough brokers"], "More replicas are asked for than there are brokers", "A topic wants a replication factor above the number of brokers in the cluster.", "Lower the topic's replicas, or add brokers."),
    (&["topic&already exists", "topicexists"], "A topic with that name exists already", "Another KafkaTopic, or someone by hand, made that topic, so this one can't take it.", "Keep one KafkaTopic per topic: delete the duplicate, or adopt the existing topic with the same name."),
    (&["partitions&cannot be decreased", "decreasing the number of partitions", "cannot decrease"], "Partitions can't be taken away", "Kafka can only add partitions to a topic, never remove them.", "Set partitions back to what the topic has, or make a new topic and move the data."),
    (&["forbidden configuration", "invalidconfiguration", "invalid config", "unknown config", "configuration option&not allowed", "is not allowed"], "A Kafka setting isn't allowed here", "Strimzi sets some options itself (listeners, broker ids, replication and security settings) and refuses them in spec.kafka.config.", "Remove that key from the config and use the field Strimzi has for it, if there is one."),
    (&["unsupported kafka version", "unknown kafka version", "kafka.spec.kafka.version", "supported versions are", "kafka version&not"], "That Kafka version isn't supported by this Strimzi", "The installed Strimzi knows a fixed list of Kafka versions and the one asked for isn't in it.", "Pick a version Strimzi's release notes list for the version you run, or upgrade Strimzi first."),
    (&["volume&resiz", "storage&cannot be", "persistent volume&size", "kafkastorage"], "Storage changes aren't allowed that way", "A disk can grow if its storage class allows it, but can't shrink, and some storage settings can't change at all.", "Only grow a size, on a storage class with allowVolumeExpansion; for anything else make a new node pool and move the data."),
    (&["timed out waiting for a node assignment", "failed to connect", "admin client", "unable to connect", "kafkaclient"], "The operator can't talk to Kafka", "It reaches Kafka's brokers through their internal listener and that fails: brokers down, or a network policy between the operator and the cluster.", "Check the broker pods below, and network policies between the operator's namespace and this one."),
    (&["connector&fail", "task&fail", "connectorstatus"], "A connector or its task failed", "A Kafka Connect connector (or one of its tasks) reports an error from its own work.", "Read the connector's status (its trace) and the Connect pod's log."),
    (&["cruise control"], "Cruise Control isn't ready", "Rebalancing needs Cruise Control, and it hasn't come up (or can't reach the brokers).", "Look at its pod and at its metrics reporter in the brokers."),
    (&["kraft", "zookeeper&migrat", "metadata version"], "A KRaft or ZooKeeper step is holding it", "Moving between ZooKeeper and KRaft (or the metadata version) happens in steps, and the operator waits at one.", "Follow Strimzi's migration steps for your version: the message names the step."),
];

// ---------- Redis ----------

const REDIS: &[Rule] = &[
    (&["no master", "master&not found", "failover&fail"], "There is no master", "The sentinels or the operator can't find (or choose) a master for the replicas to follow.", "Look at the pods below and the sentinel pods: a failover needs most sentinels to be up."),
    (&["quorum"], "The sentinels don't reach quorum", "Too few sentinels agree, so a failover can't be decided.", "Check that all sentinel pods run and can reach each other."),
    (&["cluster_state:fail", "cluster state&fail", "slots&not covered", "cluster&down"], "The Redis cluster has slots without an owner", "Some of the 16384 slots aren't served by any master, so keys in them can't be read or written.", "Check the master pods below: a master that is down with no replica to take over leaves its slots uncovered."),
    (&["maxmemory", "oom command not allowed"], "Redis is at its memory limit", "It refuses writes (or evicts keys) because it has used the memory it is allowed.", "Raise its memory (and maxmemory), or set an eviction policy, or find what fills it."),
];

// ---------- MongoDB (the community operator and Percona's) ----------

const MONGO: &[Rule] = &[
    (&["could not read password", "password secret", "passwordsecretref", "scram&secret"], "A user's password secret isn't there", "A MongoDBUser or the resource names a secret for a password that doesn't exist, or has no such key.", "Make the secret (key password unless the user names another) in the same namespace."),
    (&["error validating new spec", "validation of spec failed", "invalid spec"], "The spec is refused as invalid", "The operator checks the resource before acting on it and found something it can't use.", "The message names the field: fix it in the resource."),
    (&["feature compatibility", "featurecompatibilityversion"], "The version change waits on the compatibility version", "MongoDB moves between versions in two steps, and the feature compatibility version has to be set by the operator first.", "Check the resource's featureCompatibilityVersion against the version you move to; moving two major versions at once isn't allowed."),
    (&["updates to statefulset spec", "forbidden: updates to statefulset"], "A StatefulSet field can't be changed in place", "Kubernetes lets a StatefulSet change only a few fields; the change asked for (often the volume claim's size) isn't one.", "Delete the StatefulSet leaving its pods (kubectl delete --cascade=orphan) and the operator makes it again with the new setting. Mind the data."),
    (&["not yet in goal state", "goal state", "agent&not", "waiting for&agents", "automation config", "replica set&not ready", "replset&not ready", "waiting for replset"], "The replica set isn't in its wanted state yet", "Each pod runs an agent that applies the setup step by step, and not every one has reached the wanted state.", "Give it a few minutes. If it stays, open the pods below and read the agent's log in the one that is behind."),
    (&["tls&not found", "ca&configmap", "ca certificate", "tls.crt"], "A TLS secret or CA isn't there", "TLS is on for this resource and the certificate secret or CA config map it names is missing or incomplete.", "Make the secret (tls.crt, tls.key) and the CA config map (ca.crt) it names, in the same namespace."),
];

// ---------- RabbitMQ ----------

const RABBIT: &[Rule] = &[
    (&["noendpoints", "no endpoints available", "noendpointsavailable"], "No node answers", "The service has no ready pods behind it, so clients can't connect.", "Look at the pods below: none is ready."),
    (&["notallpodsready", "not all pods", "notallreplicasready", "replicas&ready"], "Not every node is up yet", "The cluster is a StatefulSet, rolled one pod at a time; not all pods are ready.", "Open the pod that isn't ready (below): its events and log. A node that waits for its peers during a start is normal for a minute or two."),
    (&["persistentvolumeclaim&shrink", "storage&cannot be reduced", "storage&cannot be changed", "pvc&size"], "The disk size can't be changed that way", "A disk can grow if its storage class allows it, never shrink.", "Only raise the size, on a storage class with allowVolumeExpansion."),
    (&["vm_memory_high_watermark", "memory limit", "high watermark"], "Memory is tight", "RabbitMQ stops accepting messages when it uses more than its memory watermark; a low limit makes that happen early.", "Raise the memory limit of the cluster's pods (spec.resources) or empty queues that grow."),
    (&["pauseReconciliation", "pausereconciliation"], "Reconciliation is paused", "The label rabbitmq.com/pauseReconciliation is set, so the operator leaves it as it is.", "Remove the label when the pause is over."),
];

// ---------- Tekton ----------

const TEKTON: &[Rule] = &[
    (&["pipelineruntimeout", "timed out", "exceeded its timeout"], "The run took longer than its timeout", "A pipeline run has a time limit (an hour unless set) and this one passed it, so Tekton stopped it.", "Raise spec.timeouts.pipeline (and tasks) for a long job, or find the slow task."),
    (&["pipelineruncancelled", "was cancelled", "was canceled", "cancelled pipelinerun", "cancelled tasks completed", "cancelled taskrun"], "The run was cancelled", "Someone (or a tool) asked for it to stop.", ""),
    (&["couldntgetpipeline", "couldn't retrieve pipeline", "couldntgettask", "couldn't retrieve task", "couldn't retrieve"], "A Pipeline or Task it names can't be found", "pipelineRef (or a taskRef) points at something that isn't in the namespace, or a resolver couldn't fetch it.", "Check the name and namespace in the reference, and that the Pipeline or Task exists there."),
    (&["resolution", "resolver"], "A reference couldn't be resolved", "The run takes its pipeline from Git, a bundle or the hub, and fetching it failed.", "Check the resolver's parameters (url, revision, path), its credentials and the network from Tekton's pods."),
    (&["parametermissing", "missing values", "paramsmissing", "pipeline requires workspace", "workspace&not provided", "workspace binding", "parametertypemismatch"], "A parameter or workspace it needs isn't given", "The pipeline declares a parameter or a workspace the run doesn't provide (or gives with the wrong type).", "The message names it: add it under spec.params or spec.workspaces of the run."),
    (&["pipelinevalidationfailed", "validation failed", "invalid pipeline"], "The pipeline definition is invalid", "Tekton checks the pipeline before it runs and found an error in it.", "The message names the task or parameter: fix the Pipeline."),
    (&["serviceaccount&not found", "service account&not found", "invalidserviceaccount"], "The service account it runs as isn't there", "The run names a service account that doesn't exist in the namespace.", "Make it, or fix taskRunTemplate.serviceAccountName."),
    (&["exceedednoderesources", "exceededresourcequota", "pod pending"], "No room for a task's pod", "A task's pod waits because no node has room, or the namespace's quota is used up.", "Open the pod below for what it waits for; free room or raise the quota."),
    (&["createcontainerconfigerror"], "A secret or config map a task needs isn't there", "A task's pod can't start because a secret, config map or key it mounts is missing.", "Open the pod below: its events name it."),
    (&["tasks completed&(failed:&!(failed: 0", "taskrun&has failed", "failed&step"], "A task failed", "A step of one of the tasks ended with an error, so the run stops there (tasks that depend on it are skipped).", "Open the pod of the failing task below: the step that failed is the container with a non-zero exit code; its log says why."),
];

// ---------- Policies (Kyverno, Gatekeeper) ----------

const POLICIES: &[Rule] = &[
    (&["rego_parse_error", "rego_type_error", "rego_compile_error", "rego_unsafe_var_error", "rego_recursion_error", "rego_"], "The policy code (Rego) doesn't compile", "Gatekeeper compiles a template's Rego when it is applied and found an error, so the template isn't in force.", "The message has the line and what is wrong: fix the Rego in the template and apply it again."),
    (&["conflict_error"], "Another template makes the same kind", "Two templates would create the same constraint kind.", "Keep one of them, or rename the kind in one."),
    (&["ingest_error"], "Gatekeeper can't load it", "The template or constraint is refused when Gatekeeper reads it in.", "The message says which part: fix it and apply again."),
    (&["variable", "jmespath", "failed to substitute"], "A variable in a rule can't be resolved", "A rule uses {{ }} variables or JMESPath that Kyverno can't fill in (a name that isn't there, or a context entry that fails).", "Check the variable names (request.object..., element...) and the context entries of the rule."),
    (&["no matches for kind", "unable to convert", "failed to convert gvk", "unknown resource", "kind&not found"], "A kind in the policy isn't known to the cluster", "A rule matches a kind the cluster doesn't have (its CRD isn't installed, or the group or version is wrong).", "Check spec.rules[].match.resources.kinds; install the CRD first, or correct the group/version."),
    (&["background"], "A rule can't run in background scans", "Kyverno also scans existing objects, and a rule that uses request-only data (the user, the operation) can't.", "Set spec.background to false, or remove what only exists on a request."),
    (&["failed to register webhook", "webhookconfiguration", "webhook&unavailable"], "Kyverno can't set up its webhooks", "It registers webhooks so the API server asks it about each change; that failed.", "Check the admission controller pods below and their certificate secret."),
    (&["verifyimages", "cosign", "signature&verif", "image verification"], "An image signature check can't run", "The policy verifies image signatures and the check fails (a key that doesn't match, or a registry it can't read).", "Check the public key or keyless settings of the rule and the pull credentials."),
];

// ---------- Crossplane ----------

const CROSSPLANE: &[Rule] = &[
    (&["cannot resolve package dependencies", "dependency&version", "dependency&constraint"], "A dependency can't be met", "The package needs another package (or a version range of it) that isn't installed or doesn't fit.", "Install the package the message names in a version within the range, or change the constraint."),
    (&["cannot unpack package", "cannot fetch package", "cannot get image", "cannot pull", "failed to fetch", "unauthorized", "name unknown"], "Crossplane can't download the package", "It pulls the package from a registry and that fails: a wrong address, a registry that wants a login, or no way to reach it.", "Check spec.package, the pull secret (packagePullSecrets) and the network from the Crossplane pods."),
    (&["unhealthy package revision", "package revision&unhealthy", "unhealthypackagerevision"], "The provider's pod isn't healthy", "The package is installed but the pod it runs isn't (it crashes, or can't start).", "Open the provider's pod below: its log usually says (a missing credential, a missing right, too little memory)."),
    (&["cannot apply crd", "cannot establish control", "owned by another", "crd&conflict"], "A CRD it wants belongs to another package", "Two packages (or a package and something installed by hand) both claim the same CRD.", "Remove the other owner, or the package you don't need."),
    (&["providerconfig&not found", "cannot get referenced provider config", "cannot track provider config usage"], "A ProviderConfig is missing", "Managed resources name a ProviderConfig that doesn't exist.", "Make it (with its credentials), or fix providerConfigRef on the resources."),
    (&["cannot get credentials", "failed to get credentials", "accessdenied", "access denied", "invalidclienttokenid"], "The provider can't sign in to its cloud account", "The credentials in the ProviderConfig's secret are wrong, expired or lack rights.", "Check the secret the ProviderConfig names and the rights of that account."),
    (&["cannot apply composite resource definition", "cannot apply composite", "schema&invalid", "openapiv3schema"], "The definition's schema is refused", "Crossplane makes a CRD from the XRD and the cluster refused the schema.", "The message names the field of openAPIV3Schema: fix it."),
    (&["cannot select composition", "composition&not found", "cannot compose resources"], "The composition it points at can't be used", "The claim or composite names a composition that isn't there, or the composition fails to produce resources.", "Check compositionRef or its selector, and that the composition exists."),
];

// ---------- Longhorn ----------

const LONGHORN: &[Rule] = &[
    (&["replicaschedulingfailure", "failed to schedule", "unable to schedule", "insufficient storage"], "Copies of the data can't be placed on a disk", "Longhorn keeps several replicas of a volume on different nodes and disks, and there aren't enough disks with room (or matching the tags) to place them.", "Add a disk or a node, free space, or lower the volume's number of replicas."),
    (&["diskpressure", "disk pressure", "storage available&minimal", "storage-minimal-available"], "A disk is nearly full", "Longhorn stops putting new replicas on a disk below its minimum free share (25% of the disk, unless set).", "Free space on that disk, add another, or lower the setting storage-minimal-available-percentage if you accept the risk."),
    (&["iscsiadm", "iscsid", "open-iscsi"], "The node lacks the iSCSI tools", "Longhorn attaches volumes with iSCSI and the node has no open-iscsi (or its service isn't running).", "Install open-iscsi on the node and start iscsid."),
    (&["nfs client", "nfs-common", "nfsv4", "nfs&not"], "The node lacks NFS support", "Shared (ReadWriteMany) volumes are served by NFS and the node has no client.", "Install nfs-common (or nfs-utils) on the node."),
    (&["mountpropagation", "mount propagation"], "The node can't pass mounts to pods", "Longhorn needs mount propagation in the container runtime to mount volumes into pods.", "Check the container runtime's mount settings on that node."),
    (&["kubernetesnodecordoned", "cordoned"], "The Kubernetes node is cordoned", "The node is marked unschedulable, so Longhorn doesn't put replicas on it.", "Uncordon it when the work is done."),
    (&["kubernetesnodenotready", "kubernetesnodedown", "nodedown", "node is down"], "The Kubernetes node is down", "The node isn't ready; the replicas on it are out of reach until it comes back.", "Bring the node back. Longhorn rebuilds replicas elsewhere if it stays down longer than its setting allows."),
    (&["toomanysnapshots", "too many snapshots"], "The volume has too many snapshots", "A volume can have only so many snapshots; past that new ones (and backups) fail.", "Delete snapshots you don't need, and add a retention to recurring jobs."),
];

// ---------- MetalLB ----------

const METALLB: &[Rule] = &[
    (&["no available ip", "no available address", "address&exhausted"], "No address is left in the pool", "Every address of the pool is given out, so a service that asks for one waits.", "Add addresses to the pool (spec.addresses), or free some by deleting a service that doesn't need one."),
    (&["bgp&session", "peer&not established", "hold timer"], "A BGP session with a router isn't up", "MetalLB tells the router which addresses it serves; without the session nobody outside learns them.", "Check the peer's address, ASNs and password, and that the router allows the node to connect."),
    (&["invalid", "overlap", "cidr"], "The pool's addresses are refused", "The configuration has an address range MetalLB can't use (a range that overlaps another pool, or a wrong format).", "Fix spec.addresses (CIDR or from-to) and make sure pools don't overlap."),
];

// ---------- Keycloak ----------

const KEYCLOAK: &[Rule] = &[
    (&["database", "jdbc", "postgres&connect", "db&connect"], "Keycloak can't use its database", "Keycloak keeps everything in a database and its connection fails: an address, a login, or the database not up.", "Check spec.db (host, port, user and password secrets), that the database runs, and that its network policy lets Keycloak in."),
    (&["db secret", "usernamesecret", "passwordsecret", "tlssecret", "tls secret", "missing required&secret"], "A secret it names isn't there", "Keycloak's spec names a secret (for the database login, or for TLS) that doesn't exist in the namespace.", "Make the secret, or fix the name in the spec."),
    (&["hostname"], "The hostname setting is missing or wrong", "Keycloak needs to know the address people reach it by, and refuses to start without a valid one (unless set to run without).", "Set spec.hostname.hostname (or spec.hostname.strict to false for a test)."),
    (&["http&disabled", "tls&required", "no certificate"], "Neither HTTP nor TLS is set up", "Keycloak needs TLS (a certificate secret) or HTTP switched on to start.", "Set spec.http.tlsSecret, or spec.http.httpEnabled for a test behind a proxy."),
    (&["realm&already exists", "409", "conflict"], "A realm with that name is already there", "The import wants to create a realm whose name is taken.", "Delete the realm in Keycloak, or rename the one in the import, then make the import again."),
    (&["unrecognized field", "cannot deserialize", "unexpected character", "json"], "The realm file can't be read", "The JSON in the import has a field this Keycloak doesn't know, or isn't valid JSON.", "Check the realm JSON (an export from the same version is safest)."),
    (&["waiting for more replicas", "waiting for"], "Still starting", "The operator waits for the pods to be ready after a change.", "Give it a few minutes; if it stays, open the pods below."),
];

// ---------- Flux ----------

const FLUX: &[Rule] = &[
    // The source: Git, Helm, OCI, buckets.
    (&["knownhosts", "known_hosts", "key mismatch", "host key"], "The server's SSH host key doesn't match", "Flux checks the server's SSH key against the known_hosts it was given, and the server shows another.", "If the server's key really changed, update known_hosts in the source's secret (ssh-keyscan gives it)."),
    (&["authentication required", "authentication failed", "authorization failed", "permission denied (publickey)", "ssh: unable to authenticate", "invalid username or password", "401 unauthorized", "bad credentials", "could not read username", "terminal prompts disabled", "status code: 401", "unauthorized: authentication"], "Flux can't log in to the source", "The repository, registry or bucket refused the credentials Flux has for it, or it has none.", "Check the secret named in secretRef: an expired token or a removed deploy key is the usual cause. Over ssh the key needs read access to the repository."),
    (&["repository not found", "remote repository&not found", "does not appear to be a git repository"], "The repository isn't found", "The address answers, but there is no such repository (or the account can't see it).", "Check spec.url for a typo, and that the account Flux uses can read it."),
    (&["couldn't find remote ref", "reference not found", "unable to resolve", "revision not found", "unknown revision", "no matching revision", "tag not found", "remote reference"], "The branch or tag isn't in the repository", "spec.ref names a branch, tag or commit that isn't there (renamed, deleted, or not pushed).", "Check spec.ref against the repository's branches and tags."),
    (&["failed to fetch helm repository index", "index.yaml", "failed to download index"], "The Helm repository's index can't be read", "A chart repository serves an index.yaml listing its charts, and fetching or reading it failed.", "Open the address with /index.yaml added: check it, the login, and that it is a chart repository (or set type: oci)."),
    (&["failed to pull artifact", "name unknown", "failed to determine artifact digest", "requested access to the resource is denied", "oci&not found"], "The artifact isn't found or can't be read in the registry", "Flux pulls the artifact from an OCI registry and that failed: a wrong url or tag, or no right to read it.", "Check spec.url and the tag or semver, and the credentials (secretRef or the cloud provider setting)."),
    (&["nosuchbucket", "nosuchkey", "invalidaccesskeyid", "signaturedoesnotmatch", "access denied&bucket", "bucket&not found"], "The bucket refuses access or isn't there", "Flux reads the bucket and the storage said no: a wrong name or endpoint, or wrong keys.", "Check bucketName, endpoint and the keys in the secret."),
    (&["no chart version found", "no chart name found", "chart&not found", "failed to get chart version", "chart version&not"], "The chart or its version isn't found", "The chart repository has no such chart at that version (or the version range matches nothing).", "Check chart and version against what the repository lists (helm search repo)."),
    (&["no matching signatures", "signature verification", "verification&failed", "cosign"], "A signature check failed", "The source is set to verify signatures and the artifact's doesn't match the key or identity given.", "Check spec.verify (the public key or the keyless identity) against who signed."),
    (&["no such host", "dial tcp", "i/o timeout", "connection refused", "tls handshake timeout", "context deadline exceeded&source", "network is unreachable", "no route to host", "connection reset"], "Flux can't reach the source", "The source controller's connection fails: DNS, a firewall or proxy, or a server that's down.", "From a pod in flux-system test the address (DNS, proxy, firewall). spec.proxy can name a proxy."),
    // The Kustomization.
    (&["already registered id", "may not add resource"], "Two files make the same object", "Kustomize found the same kind, name and namespace twice in what it builds.", "Remove one of the two, or give them different names or namespaces."),
    (&["decryption failed", "failed to decrypt", "sops", "no age identity", "cannot decrypt"], "Flux can't decrypt the secrets in the repository", "Files in the repository are encrypted (SOPS) and Flux has no working key for them.", "Check the secret named in spec.decryption.secretRef (age key, GPG key or the cloud key's access)."),
    (&["post build", "postbuild", "substitutefrom", "substitute&var"], "A variable to fill in isn't given", "The Kustomization replaces ${variables} in the manifests, and one isn't set (or the config map or secret it reads isn't there).", "Check spec.postBuild.substitute and substituteFrom, and that what they name exists (or mark it optional)."),
    (&["no matches for kind", "ensure crds are installed", "resource mapping not found"], "A kind isn't known to the cluster yet", "The manifests use a custom kind (a CRD) that isn't installed, or not in that version, at the time Flux applies them.", "Apply the CRDs first: put them in a Kustomization the others dependOn."),
    (&["field is immutable", "is immutable"], "A field can't be changed in place", "The cluster doesn't let that field of an existing object change (a Job's template, a Service's clusterIP).", "Delete the object (mind what it holds) and Flux makes it again, or set force: true on the Kustomization so Flux recreates such objects."),
    (&["kustomize build failed", "accumulating resources", "kustomization.yaml", "unable to find one of", "kustomize&error"], "Kustomize can't build the folder", "Building the folder failed: a file that isn't there, a patch whose target isn't found, or a bad field.", "Run kustomize build on that folder on a computer (or flux build kustomization): the first error line says what."),
    (&["namespace&not found"], "The namespace isn't there", "What Flux applies goes to a namespace that doesn't exist, and nothing makes it first.", "Add the Namespace to what is applied (in an earlier Kustomization), or make it."),
    (&["health check failed", "timeout waiting for", "status: 'inprogress'", "healthchecks"], "Something it applied didn't become ready in time", "Flux applied everything and then waits for the objects it checks; one didn't report ready within the timeout.", "Look at the object the message lists: its pods, events and logs. Raise spec.timeout if it is only slow."),
    (&["source artifact not found", "artifact&not found", "artifactfailed", "artifact&not ready", "waiting for&artifact"], "The source has no artifact yet", "The Kustomization builds from what its source fetched, and the source hasn't got anything to give.", "Look at the source it points at (it is in the chain): fix that first and this follows."),
    (&["dependency&not ready", "dependencynotready"], "It waits for something it depends on", "Flux applies this one only after what spec.dependsOn names is ready.", "Fix the one it waits for first: it is the one listed before it."),
    (&["dry-run failed"], "The cluster refused what Flux tried to apply", "Flux tests every apply as a dry run first, and one of the objects was refused.", "The text after 'error:' says which object and why."),
    // The Helm release.
    (&["install retries exhausted", "upgrade retries exhausted", "retries exhausted", "retriesexceeded"], "Flux gave up retrying", "The release failed more times than its retries allow, so Flux stopped trying (it is stalled).", "Fix what the failure says, then ask Flux to try again (flux reconcile helmrelease --force) or change the release."),
    (&["exists and cannot be imported", "invalid ownership metadata", "rendered manifests contain a resource that already exists"], "An object exists that Helm doesn't own", "The chart wants to make an object whose name is taken by something Helm didn't make.", "Delete the old object, or give it Helm's labels and annotations (meta.helm.sh/release-name, release-namespace, app.kubernetes.io/managed-by=Helm) so Helm adopts it."),
    (&["another operation (install/upgrade/rollback) is in progress", "pending-install", "pending-upgrade", "has no deployed releases"], "Helm's release is stuck half done", "An earlier install or upgrade was cut off (the controller restarted, say) and left the release locked.", "Ask Flux to reconcile with force; if it stays, someone who may change the cluster rolls back or removes the release with helm."),
    (&["timed out waiting for the condition", "helm install failed&timed out", "helm upgrade failed&timed out"], "The release didn't become ready in time", "Helm applied the chart and waited for its objects to be ready; they weren't in time.", "Look at the release's pods: an image that can't be pulled, a pod that crashes, or one that can't be placed. Raise spec.timeout if it is only slow."),
    (&["valuesfrom", "could not find&in configmap", "could not find&in secret", "values&key&not found"], "A source of values isn't there", "spec.valuesFrom names a config map or secret (or a key in one) that doesn't exist.", "Make it, fix the name, or mark it optional."),
    (&["chart pull error", "failed to get chart", "helmchart&not ready", "chart&not ready"], "The chart can't be fetched", "The release's HelmChart (made from its source) isn't ready, so there is no chart to install.", "Look at the HelmChart and its source in the chain above."),
    (&["template:", "error calling", "nil pointer", "execution error", "yaml parse error", "values don't meet the specifications", "values.yaml", "coalesce.go"], "The chart's templates fail with the values given", "Rendering the chart's templates with spec.values stops with an error; the first lines say which template.", "Run helm template with the same chart version and values on a computer. 'required' and 'nil pointer' errors mean a value is missing."),
    (&["test failed", "helm test"], "The chart's test failed", "The release was installed, and the test hooks it ships with failed.", "Read the test pod's log. spec.test.ignoreFailures lets the release stand if the test is unreliable."),
    (&["unable to build kubernetes objects", "unable to continue with install", "unable to continue with update"], "Helm can't apply the chart's objects", "Helm made the objects from the chart and the cluster refused one of them.", "The message names the object and why."),
    (&["helm install failed", "helm upgrade failed", "helm uninstall failed", "helm rollback failed"], "Helm couldn't finish the release", "Helm's own error is in the message, after the colon; its last log lines follow.", "Read the part after the colon first."),
    (&["not ready&suspend", "suspended"], "It is suspended", "Flux doesn't apply it while it is suspended.", "Resume it (flux resume) when the pause is over."),
];

// ---------- External Secrets ----------

const ESO: &[Rule] = &[
    (&["could not get secretstore", "could not get clustersecretstore", "secretstore&not found", "clustersecretstore&not found", "secretstore&does not exist"], "Its store isn't there", "The ExternalSecret names a SecretStore (or ClusterSecretStore) that doesn't exist, or is of the other kind.", "Make the store, or fix secretStoreRef (name and kind). A SecretStore must be in the same namespace."),
    (&["not ready&store", "store&not ready", "secretstorenotready", "storenotready"], "Its store isn't ready", "The store it reads from reports a problem, so nothing is fetched through it.", "Fix the store first: it is in the list of stores."),
    (&["namespace&not allowed", "denied by&conditions", "not allowed&namespace"], "This namespace isn't allowed to use the store", "A ClusterSecretStore can limit which namespaces use it (spec.conditions) and this one isn't among them.", "Add the namespace to the store's conditions, or use a SecretStore in the namespace."),
    (&["vault is sealed", "sealed"], "Vault is sealed", "Vault answers nothing until it is unsealed, so every secret read from it fails.", "Unseal Vault (see its pods in the page). The secrets recover by themselves at the next refresh."),
    (&["no handler for route", "unsupported path"], "Vault has nothing at that path", "The path doesn't fit the secret engine: for a KV version 2 engine the API path has /data/ in it.", "Check the store's path and version (v1 or v2) and the secret's key."),
    (&["status code: 403", "403 forbidden", "http 403", "accessdenied", "access denied", "not authorized", "unauthorized", "permission denied", "permissiondenied", "invalidclienttokenid", "unrecognizedclientexception", "expiredtoken", "invalid_grant", "invalid token", "authentication failed", "invalid credentials", "status code: 401", "401 unauthorized", "invalidsignatureexception", "signature does not match", "access_denied"], "The provider refused the login or the rights", "The store's credentials are wrong or expired, or the account they belong to may not read this secret.", "Check the secret with the store's login (or the cloud role it runs as) and its policy for this secret."),
    (&["throttl", "toomanyrequests", "status code: 429", "rate limit", "rate exceeded"], "The provider is limiting the requests", "Many secrets refreshed together (or too often) go over the provider's rate limit.", "Raise refreshInterval on the busy secrets, or ask the provider for a higher limit."),
    (&["could not execute template", "failed to render template", "executing template", "template:"], "The template in the ExternalSecret has an error", "spec.target.template is run on the values, and it fails.", "The message has the line and what's wrong: fix spec.target.template."),
    (&["is not owned by", "not owned by", "owned by another", "creationpolicy"], "A secret with that name exists and isn't this one's", "The ExternalSecret wants to own a secret that already exists and was made by something else.", "Delete or rename the old secret, or set spec.target.creationPolicy to Merge or Orphan."),
    (&["invalid character", "cannot unmarshal", "unmarshal", "json&invalid", "invalid json"], "The value isn't the format asked for", "The ExternalSecret reads the value as JSON (a property, or dataFrom extract) and it isn't valid JSON.", "Use a plain data entry without property, or store the value as JSON."),
    (&["property&not found", "property&does not exist", "could not find property", "cannot find property"], "The property isn't in the secret's value", "The value exists but has no such key inside (remoteRef.property).", "Check remoteRef.property against the JSON the provider holds."),
    (&["cannot find secret data for key", "resourcenotfoundexception", "secretnotfound", "secret does not exist", "secret not found", "was not found in this key vault", "not found or has no versions", "no secret exist", "secret_not_found", "status code: 404"], "The key isn't in the provider", "The provider has nothing at the name or path the ExternalSecret asks for: a typo, another region or project, not created yet, or a deleted version.", "Check remoteRef.key (and version) against what the provider holds, and the region, project or path prefix of the store."),
    (&["no such host", "dial tcp", "i/o timeout", "connection refused", "context deadline exceeded", "tls handshake timeout", "network is unreachable", "no route to host", "eof"], "The provider can't be reached", "The operator's connection to the provider fails: DNS, egress or a firewall, a proxy, or the provider is down.", "Test the address from the operator's namespace (network policies, proxy settings, DNS)."),
    (&["invalidproviderconfig", "unable to validate", "could not validate", "invalid provider config", "validation&store"], "The store's settings are refused", "The store was checked when it was applied (and again regularly) and what it names doesn't work.", "Read the message and check the region, the auth fields and what they point at in spec.provider."),
    (&["could not find secret", "secrets \"&not found", "secret&not found"], "The secret with the store's login isn't there", "The store names a secret (for its access key or token) that doesn't exist in the namespace it looks in.", "Make the secret, or fix the name and namespace in the store."),
];

fn rules_of(op: &str) -> &'static [Rule] {
    match op {
        "kafka" => KAFKA,
        "redis" => REDIS,
        "mongodb" => MONGO,
        "rabbitmq" => RABBIT,
        "tekton" => TEKTON,
        "policies" => POLICIES,
        "crossplane" => CROSSPLANE,
        "longhorn" => LONGHORN,
        "metallb" => METALLB,
        "keycloak" => KEYCLOAK,
        "flux" => FLUX,
        "secrets" => ESO,
        _ => &[],
    }
}

/// The rule that fits what an operator said (`reason` and `message` of a condition): its own rules first, then what
/// every operator shares.
pub(super) fn explain(op: &str, reason: &str, msg: &str) -> Option<&'static Rule> {
    let hay = format!("{reason} {msg}").to_lowercase();
    rules_of(op).iter().chain(COMMON).find(|r| r.0.iter().any(|p| fits(&hay, p)))
}

// ---------- conditions ----------

/// Types that say something is wrong when they're true.
const NEGATIVE: &[&str] = &["degraded", "failed", "failure", "stalled", "error", "erroroccurred", "reconcileerror", "haserrors", "unhealthy", "notready", "stuck"];
/// Types that say something is well when they're true.
const POSITIVE: &[&str] = &["ready", "available", "healthy", "installed", "established", "offered", "succeeded", "synced", "responsive", "initialized", "clusteravailable", "allreplicasready", "reconcilesuccess", "nowarnings", "scheduled", "schedulable", "created", "validated", "reconciled", "done"];
/// Reasons that say the operator is only waiting, or was told to stop.
const CALM: &[&str] = &["cancelled", "canceled", "pipelineruncancelled", "reconciliationpaused", "paused"];

/// Whether a condition says something is wrong, and how much. None when it's fine or says nothing.
pub(super) fn bad_condition(t: &str, status: &str, reason: &str) -> Option<Tone> {
    let t = t.to_lowercase();
    let t = t.as_str();
    let reason = reason.to_lowercase();
    let busy = ["progress", "reconcil", "initializ", "creating", "pending", "starting", "running", "waiting", "rolling"].iter().any(|w| reason.contains(w));
    let calm = CALM.contains(&reason.as_str());
    let top = |tone: Tone| if calm { Tone::Info } else { tone };
    if NEGATIVE.contains(&t) || t.ends_with("failed") || t.ends_with("error") {
        return (status == "True").then(|| top(Tone::Danger));
    }
    match t {
        "warning" | "warnings" | "haswarnings" | "toomanysnapshots" => (status == "True").then_some(Tone::Warning),
        "paused" | "reconciliationpaused" | "rollingupdate" => (status == "True").then_some(Tone::Info),
        _ if POSITIVE.contains(&t) => match status {
            "True" => None,
            "False" if t == "nowarnings" => Some(Tone::Warning),
            "False" if busy || t == "done" => Some(Tone::Info),
            "False" => Some(top(Tone::Danger)),
            // Not known yet: a run that is going, an object that is new.
            _ => Some(Tone::Info),
        },
        _ => None,
    }
}

const GENERIC_TODO: &str = "Read the message. Then the pods behind it (below) and the operator's own pods: their events and logs say more.";

/// One condition as a cause (when it says something is wrong): by a rule when one fits, else in the operator's words.
pub(super) fn condition_cause(op: &str, c: &Value) -> Option<Cause> {
    let (t, status, reason) = (text(&c["type"]), text(&c["status"]), text(&c["reason"]));
    let mut tone = bad_condition(&t, &status, &reason)?;
    let msg = text(&c["message"]);
    let msg = msg.trim();
    // "Waiting for more replicas": on its way, not broken (what is broken is said by another condition).
    if tone == Tone::Danger && msg.to_lowercase().starts_with("waiting for") {
        tone = Tone::Warning;
    }
    Some(from_message(op, tone, &t, &status, &reason, msg))
}

fn from_message(op: &str, tone: Tone, t: &str, status: &str, reason: &str, msg: &str) -> Cause {
    if let Some(r) = explain(op, reason, msg) {
        return cause(tone, r.1, r.2, msg, r.3);
    }
    let positive = POSITIVE.contains(&t.to_lowercase().as_str());
    if tone == Tone::Info {
        let word = if status == "Unknown" || status.is_empty() { "not known yet" } else { "in progress" };
        let title = if reason.is_empty() || reason == "Unknown" { format!("{}: {word}", face::spaced(t)) } else { face::spaced(reason) };
        return cause(tone, title, "The operator is still working on it, or hasn't looked yet. This is usual just after a change.", msg, "");
    }
    let title = if positive {
        let base = if t.eq_ignore_ascii_case("ready") { "Not ready".to_string() } else { format!("Not {}", face::spaced(t).to_lowercase()) };
        if reason.is_empty() { base } else { format!("{base}: {}", face::spaced(reason).to_lowercase()) }
    } else {
        face::spaced(t)
    };
    cause(tone, title, "The operator reports this about it; its own words are below.", msg, GENERIC_TODO)
}

// ---------- the object's own state besides conditions ----------

fn sum(v: &[&Value]) -> i64 {
    v.iter().map(|x| x.as_i64().unwrap_or(0)).sum()
}

/// What a MetalLB pool says about its addresses: (given out, all).
pub(super) fn pool_use(o: &Value) -> Option<(i64, i64)> {
    let st = &o["status"];
    if !["assignedIPv4", "availableIPv4", "assignedIPv6", "availableIPv6"].iter().any(|k| st[*k].is_number()) {
        return None;
    }
    let given = sum(&[&st["assignedIPv4"], &st["assignedIPv6"]]);
    Some((given, given + sum(&[&st["availableIPv4"], &st["availableIPv6"]])))
}

/// How the object is by its own state (a phase, a robustness, the counts of a pool), apart from its conditions.
fn state_causes(op: &str, kind: &str, o: &Value, now: i64) -> Vec<Cause> {
    let mut out = vec![];
    let st = &o["status"];
    match (op, kind) {
        ("longhorn", "Volume") => {
            let n = o["spec"]["numberOfReplicas"].as_i64();
            let copies = n.map(|n| format!("It wants {n} copies (replicas) of its data. ")).unwrap_or_default();
            match st["robustness"].as_str() {
                Some("degraded") => out.push(cause(Tone::Warning, "Fewer healthy copies than wanted", format!("{copies}Some are down or being rebuilt. It keeps working while one is healthy, but a second failure now could lose data."), "", "Wait if a rebuild is going (Longhorn's own page shows it). If it isn't, check the nodes and disks the copies are on, and the Longhorn pods below.")),
                Some("faulted") => out.push(cause(Tone::Danger, "No healthy copy is left", format!("{copies}None is healthy, so the volume can't be used."), "", "Don't delete the volume or its replicas. In Longhorn's own page look at each replica and salvage one; check the nodes and disks first.")),
                _ => {}
            }
        }
        ("longhorn", "Node") => {
            if o["spec"]["allowScheduling"] == false {
                out.push(cause(Tone::Info, "No new copies are placed here", "Scheduling is switched off for this node in Longhorn.", "", "Switch it on in Longhorn when the node should take volumes again."));
            }
            if o["spec"]["evictionRequested"] == true {
                out.push(cause(Tone::Info, "Its copies are being moved away", "An eviction was asked for, so Longhorn rebuilds what is on this node elsewhere.", "", ""));
            }
            if let Some(disks) = st["diskStatus"].as_object() {
                for (name, d) in disks {
                    for c in d["conditions"].as_array().into_iter().flatten() {
                        if let Some(mut k) = condition_cause(op, c) {
                            k.title = format!("Disk {name}: {}", k.title);
                            out.push(k);
                        }
                    }
                }
            }
        }
        ("policies", _) => {
            // Gatekeeper's template: what each of its pods says about it.
            for e in st["byPod"].as_array().into_iter().flatten().flat_map(|p| p["errors"].as_array().into_iter().flatten()) {
                out.push(from_message(op, Tone::Danger, "Error", "True", e["code"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or("")));
            }
            if st["created"] == false && out.is_empty() {
                out.push(cause(Tone::Warning, "Not created yet", "Gatekeeper hasn't made the constraint kind from this template.", "", "Look at the Gatekeeper pods below; give it a minute."));
            }
            // Kyverno before its conditions: `ready`.
            if st["ready"] == false && st["conditions"].as_array().map(|c| c.is_empty()).unwrap_or(true) {
                out.push(cause(Tone::Danger, "Not ready", "Kyverno reports the policy as not ready, so it isn't in force.", "", "Check the Kyverno pods below and their log for this policy's name."));
            }
        }
        ("metallb", "IPAddressPool") => {
            if let Some((given, all)) = pool_use(o) {
                let left = all - given;
                if all > 0 && left <= 0 {
                    out.push(cause(Tone::Warning, "No address is left in the pool", format!("All {all} addresses are given out, so a service that asks for one waits."), "", "Add addresses to the pool (spec.addresses), or free some by deleting a service that doesn't need one."));
                } else if all > 0 && left * 10 <= all {
                    out.push(cause(Tone::Info, format!("Nearly full: {left} of {all} addresses left"), "A few more services and the next one waits for an address.", "", "Add addresses to the pool before it is full."));
                }
            }
        }
        _ => {}
    }
    // A phase or state word on its own (MongoDB, Percona, Kafka Connect and others keep one besides conditions).
    if !out.iter().any(|c| c.tone == Tone::Danger) {
        let word = [&st["phase"], &st["state"]].iter().find_map(|v| v.as_str()).unwrap_or("");
        let w = word.to_lowercase();
        let msg = ["message", "reason"].iter().find_map(|k| st[*k].as_str()).unwrap_or("");
        if matches!(w.as_str(), "failed" | "error" | "errored" | "failing") || (w.contains("fail") || w.contains("error")) {
            // A phase that says the same as a condition already said isn't said twice (the caller drops what repeats).
            out.push(from_message(op, Tone::Danger, "Phase", "True", word, msg));
            if let Some(c) = out.last_mut() {
                if c.title == format!("Phase") {
                    c.title = face::spaced(word);
                    c.why = "The operator reports this state for it.".into();
                }
            }
        } else if matches!(w.as_str(), "pending" | "initializing" | "creating" | "bootstrap" | "reconciling" | "updating") {
            let age = pod::time_of(&o["metadata"]["creationTimestamp"]).map(|t| now - t).unwrap_or(0);
            if age > 15 * 60 && out.iter().all(|c| c.tone != Tone::Warning) {
                out.push(cause(Tone::Warning, format!("Still {} after {}", w, kube::human_duration(age)), "Setting up normally takes a few minutes; one that stays like this is waiting for something.", msg, "Open the pods below: their state and events say what it waits for."));
            } else if age <= 15 * 60 {
                out.push(cause(Tone::Info, face::spaced(word), "The operator is still setting it up. This is usual just after it was made.", msg, ""));
            }
        }
    }
    // Told to leave alone.
    let md = &o["metadata"];
    for (map, what) in [(&md["annotations"], "annotation"), (&md["labels"], "label")] {
        for (k, v) in map.as_object().into_iter().flatten() {
            let k_ = k.to_lowercase();
            if (k_.contains("pause-reconciliation") || k_.contains("pausereconciliation")) && v.as_str().map(|s| s.eq_ignore_ascii_case("true")).unwrap_or(false) {
                out.push(cause(Tone::Info, "Reconciliation is paused", format!("The {what} {k} is set, so the operator leaves it as it is."), "", format!("Remove the {what} when the pause is over.")));
            }
        }
    }
    out
}

/// Why it can't go away, when it has been asked to.
fn deleting(o: &Value, now: i64) -> Option<Cause> {
    let t = pod::time_of(&o["metadata"]["deletionTimestamp"])?;
    if now - t < 120 {
        return None;
    }
    let fins: Vec<String> = o["metadata"]["finalizers"].as_array().into_iter().flatten().map(text).collect();
    Some(cause(Tone::Warning, format!("Being deleted for {}", kube::human_duration(now - t)), "It was asked to go and is held by a finalizer: something has to clean up first, and it hasn't.", &fins.join(", "), "The operator has to be running to do it: check its pods. As a last resort the finalizer can be removed by hand, leaving what it guarded behind."))
}

// ---------- the pods behind an object ----------

/// The pods behind one object, from the pods read: by the labels and owners the operator puts on them.
pub(super) fn pods_behind<'a>(op: &str, kind: &str, o: &Value, pods: &[&'a Value]) -> Vec<&'a Value> {
    let (name, ns) = (name_of(o), ns_of(o));
    if name.is_empty() {
        return vec![];
    }
    let label = |p: &Value, k: &str| p["metadata"]["labels"][k].as_str().unwrap_or("").to_string();
    let owned = |p: &Value| p["metadata"]["ownerReferences"].as_array().into_iter().flatten().any(|r| r["name"].as_str() == Some(name));
    pods.iter()
        .filter(|p| ns.is_empty() || ns_of(p) == ns)
        .filter(|p| match (op, kind) {
            ("kafka", _) => label(p, "strimzi.io/cluster") == name && label(p, "strimzi.io/kind") == kind,
            ("redis", _) => {
                let app = label(p, "app");
                app == name || ["-leader", "-follower", "-master", "-slave", "-sentinel"].iter().any(|s| app == format!("{name}{s}")) || label(p, "redisfailovers.databases.spotahome.com/name") == name || label(p, "app.kubernetes.io/instance") == name || label(p, "redis.io/cluster") == name
            }
            ("mongodb", _) => owned(p) || label(p, "app") == format!("{name}-svc") || label(p, "app.kubernetes.io/instance") == name,
            ("rabbitmq", "RabbitmqCluster") => label(p, "app.kubernetes.io/name") == name,
            ("keycloak", _) => owned(p) || label(p, "app.kubernetes.io/instance") == name,
            ("tekton", "PipelineRun") => label(p, "tekton.dev/pipelineRun") == name,
            ("crossplane", "Provider") => label(p, "pkg.crossplane.io/provider") == name,
            _ => false,
        })
        .copied()
        .collect()
}

/// The operator's own pods among the pods read.
pub(super) fn operator_pods<'a>(op: &str, pods: &[&'a Value]) -> Vec<&'a Value> {
    let prefixes: &[&str] = match op {
        "kafka" => &["strimzi-cluster-operator"],
        "redis" => &["redis-operator"],
        "mongodb" => &["mongodb-kubernetes-operator", "percona-server-mongodb-operator"],
        "rabbitmq" => &["rabbitmq-cluster-operator", "messaging-topology-operator"],
        "keycloak" => &["keycloak-operator"],
        "tekton" => &["tekton-pipelines-controller", "tekton-pipelines-webhook", "tekton-events-controller"],
        "policies" => &["kyverno-admission-controller", "kyverno-background-controller", "kyverno-cleanup-controller", "kyverno-reports-controller", "gatekeeper-controller-manager", "gatekeeper-audit"],
        "crossplane" => &["crossplane-"],
        "longhorn" => &["longhorn-manager", "longhorn-driver-deployer", "longhorn-ui", "longhorn-csi-plugin", "instance-manager", "engine-image"],
        "metallb" => &["controller-", "speaker-", "metallb-"],
        _ => &[],
    };
    let ns_only = match op {
        "metallb" => "metallb-system",
        _ => "",
    };
    pods.iter().filter(|p| (ns_only.is_empty() || ns_of(p) == ns_only) && prefixes.iter().any(|x| name_of(p).starts_with(x))).filter(|p| op != "metallb" || ns_of(p) == "metallb-system").copied().collect()
}

/// A pod as the page needs it.
pub(super) struct PodLine {
    pub name: String,
    pub ns: String,
    pub status: String,
    pub tone: Tone,
    pub ready: bool,
    pub restarts: i64,
    /// A pod of a finished run (a Tekton task, a job): not counted as missing.
    pub done: bool,
}

pub(super) fn pod_line(p: &Value) -> PodLine {
    let phase = p["status"]["phase"].as_str().unwrap_or("");
    let mut status = resources::pod_status(p);
    // A pod that failed, whose first container happened to end well (a Tekton task's steps).
    if phase == "Failed" && matches!(status.as_str(), "Completed" | "Failed" | "Error") {
        status = match failed_step(p) {
            Some((step, code)) => format!("Failed: step {step}, exit code {code}"),
            None if status == "Completed" => "Failed".into(),
            None => status,
        };
    }
    let done = phase == "Succeeded";
    let ready = !done && p["status"]["phase"] == "Running" && pod::cond(p, "Ready").map(|c| c["status"] == "True").unwrap_or(false) && p["metadata"]["deletionTimestamp"].is_null();
    let restarts = p["status"]["containerStatuses"].as_array().into_iter().flatten().map(|c| c["restartCount"].as_i64().unwrap_or(0)).sum();
    let tone = if ready || done {
        Tone::Success
    } else if phase == "Failed" {
        Tone::Danger
    } else if status == "Running" {
        // Running, and not ready: the readiness check doesn't pass.
        Tone::Warning
    } else {
        resources::status_tone(&status)
    };
    PodLine { name: name_of(p).to_string(), ns: ns_of(p).to_string(), status: if status == "Running" && !ready && !done { "Running, not ready".into() } else { status }, tone, ready, restarts, done }
}

/// (ready, to be ready) of the pods; the pods of finished runs aren't counted.
pub(super) fn pod_counts(pods: &[&Value]) -> (usize, usize) {
    let lines: Vec<PodLine> = pods.iter().map(|p| pod_line(p)).collect();
    (lines.iter().filter(|l| l.ready).count(), lines.iter().filter(|l| !l.done).count())
}

/// The pods in one cell: "3/3", "2/3", "done", or "-" when there are none.
pub(super) fn pod_cell(pods: &[&Value]) -> String {
    let (ready, all) = pod_counts(pods);
    if pods.is_empty() {
        "-".into()
    } else if all == 0 {
        "done".into()
    } else {
        format!("{ready}/{all}")
    }
}

/// The pods that aren't well, worst first.
pub(super) fn pods_not_well(pods: &[&Value]) -> Vec<PodLine> {
    let mut v: Vec<PodLine> = pods.iter().map(|p| pod_line(p)).filter(|l| !l.ready && !l.done).collect();
    v.sort_by(|a, b| argo::rank_of(a.tone).cmp(&argo::rank_of(b.tone)).then(a.name.cmp(&b.name)));
    v
}

/// "name: status (restarted 3 times)" for up to three.
fn pod_words(bad: &[PodLine]) -> String {
    let mut parts: Vec<String> = bad.iter().take(3).map(|l| format!("{}: {}{}", l.name, l.status, if l.restarts > 0 { format!(" (restarted {} time{})", l.restarts, if l.restarts == 1 { "" } else { "s" }) } else { String::new() })).collect();
    if bad.len() > 3 {
        parts.push(format!("and {} more", bad.len() - 3));
    }
    parts.join("; ")
}

/// What stopped a Tekton task: the step (a container named step-…) that ended with an error, and the task.
pub(super) fn tekton_step(p: &Value) -> Option<String> {
    let task = p["metadata"]["labels"]["tekton.dev/pipelineTask"].as_str().or_else(|| p["metadata"]["labels"]["tekton.dev/task"].as_str()).unwrap_or("");
    let (step, code) = failed_step(p)?;
    Some(format!("{}step {step} ended with exit code {code}", if task.is_empty() { String::new() } else { format!("task {task}, ") }))
}

/// The step (a container named step-…) that ended with an error: (its name, its exit code).
fn failed_step(p: &Value) -> Option<(String, i64)> {
    p["status"]["containerStatuses"].as_array().into_iter().flatten().find_map(|c| {
        let code = c["state"]["terminated"]["exitCode"].as_i64().filter(|c| *c != 0)?;
        Some((c["name"].as_str()?.strip_prefix("step-")?.to_string(), code))
    })
}

/// What the pods behind an object say: nothing when they are well (or there are none), else one cause with the
/// worst pod's own reason and what to do about it.
pub(super) fn pod_cause(op: &str, pods: &[&Value]) -> Option<Cause> {
    let bad = pods_not_well(pods);
    if bad.is_empty() {
        return None;
    }
    let (_, all) = pod_counts(pods);
    let tone = if bad.iter().any(|l| l.tone == Tone::Danger) { Tone::Danger } else if bad.iter().any(|l| l.tone == Tone::Warning) { Tone::Warning } else { Tone::Info };
    let worst: Vec<&Value> = pods.iter().filter(|p| bad.iter().any(|b| b.name == name_of(p))).copied().collect();
    let mut clues: Vec<_> = worst.iter().flat_map(|p| pod_clues(p, None)).collect();
    clues.sort_by_key(|c| std::cmp::Reverse(c.weight));
    let mut said = clues.first().and_then(|c| c.proof.first().cloned()).unwrap_or_default();
    if op == "tekton" {
        if let Some(s) = worst.iter().find_map(|p| tekton_step(p)) {
            said = s;
        }
    }
    let title = if tone == Tone::Info { format!("{} of {all} pods are starting", bad.len()) } else { format!("{} of {all} pods {}", bad.len(), if bad.len() == 1 { "isn't ready" } else { "aren't ready" }) };
    let why = format!("{}.", pod_words(&bad));
    let todo = clues.first().map(|c| c.next.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| if tone == Tone::Info { String::new() } else { "Open a pod below: its events and log say why.".into() });
    Some(cause(tone, title, why, &said, todo))
}

/// The operator's own pods, when some aren't well: nothing here is acted on while it is down.
pub(super) fn operator_cause(op: &str, pods: &[&Value]) -> Option<Cause> {
    let ours = operator_pods(op, pods);
    let bad = pods_not_well(&ours);
    let bad: Vec<PodLine> = bad.into_iter().filter(|l| l.tone != Tone::Info).collect();
    if bad.is_empty() {
        return None;
    }
    let worst: Vec<&Value> = ours.iter().filter(|p| bad.iter().any(|b| b.name == name_of(p))).copied().collect();
    let mut clues: Vec<_> = worst.iter().flat_map(|p| pod_clues(p, None)).collect();
    clues.sort_by_key(|c| std::cmp::Reverse(c.weight));
    let tone = if bad.iter().any(|l| l.tone == Tone::Danger) { Tone::Danger } else { Tone::Warning };
    Some(cause(tone, "Its own pods aren't well", format!("{}. While they are down nothing here is acted on: changes aren't made and problems aren't repaired.", pod_words(&bad)), &clues.first().and_then(|c| c.proof.first().cloned()).unwrap_or_default(), clues.first().map(|c| c.next.clone()).unwrap_or_else(|| "Open its pod: events and log say why.".into())))
}

// ---------- all of it, for one object ----------

/// Why an object is how it is, and what to do about each thing: the worst first. `pods` are the pods behind it when
/// they were read. For an object that is well there is nothing (or only what is worth knowing).
pub(super) fn object_causes(op: &str, kind: &str, o: &Value, now: i64, pods: Option<&[&Value]>) -> Vec<Cause> {
    let mut out: Vec<Cause> = vec![];
    out.extend(deleting(o, now));
    for c in o["status"]["conditions"].as_array().into_iter().flatten() {
        out.extend(condition_cause(op, c));
    }
    out.extend(state_causes(op, kind, o, now));
    if let Some(pods) = pods {
        out.extend(pod_cause(op, pods));
    }
    finish(out)
}

/// Said once, the worst first.
pub(super) fn finish(mut out: Vec<Cause>) -> Vec<Cause> {
    let mut seen: Vec<(String, String)> = vec![];
    out.retain(|c| {
        let k = (c.title.clone(), c.said.clone());
        if seen.contains(&k) {
            return false;
        }
        seen.push(k);
        true
    });
    // What the same message says under two conditions (Strimzi's Ready and NotReady): once.
    let mut said: Vec<String> = vec![];
    out.retain(|c| {
        if c.said.is_empty() || c.tone == Tone::Info {
            return true;
        }
        if said.contains(&c.said) {
            return false;
        }
        said.push(c.said.clone());
        true
    });
    out.sort_by_key(|c| argo::rank_of(c.tone));
    out
}

/// The state shown for an object: what its own conditions give (`face::generic`), made better where that says
/// nothing, and then no better than its worst cause.
pub(super) fn state_of(op: &str, kind: &str, o: &Value, causes: &[Cause]) -> (Tone, String) {
    let (mut tone, mut word, _) = face::generic(o);
    // A word of our own (a pool's use, a volume's robustness) isn't replaced below.
    let mut own = false;
    if word.is_empty() || (op == "longhorn" && kind == "Volume") {
        if let ("metallb", "IPAddressPool", Some((given, all))) = (op, kind, pool_use(o)) {
            word = format!("{given} of {all} used");
            tone = Tone::Success;
            own = true;
        } else if op == "longhorn" && kind == "Volume" {
            let (s, r) = (text(&o["status"]["state"]), text(&o["status"]["robustness"]));
            if !s.is_empty() {
                let first = face::spaced(&s);
                let first: String = first.chars().next().map(|c| c.to_uppercase().collect::<String>() + &first[c.len_utf8()..]).unwrap_or_default();
                word = if r.is_empty() || r == "unknown" { first } else { format!("{first}, {r}") };
                tone = match r.as_str() { "healthy" => Tone::Success, "degraded" => Tone::Warning, "faulted" => Tone::Danger, _ => Tone::Muted };
                own = true;
            }
        }
    }
    if op == "tekton" {
        if let Some(c) = pod::cond(o, "Succeeded").filter(|c| c["status"] == "Unknown") {
            let r = text(&c["reason"]);
            word = if r.is_empty() { "Running".into() } else { face::spaced(&r) };
            tone = Tone::Info;
            own = true;
        }
    }
    let worst = causes.iter().map(|c| c.tone).min_by_key(|t| argo::rank_of(*t));
    if let Some(worst) = worst {
        // A cause that's only "in progress" doesn't take away a good state, and one that's worse than the state does.
        if argo::rank_of(worst) < argo::rank_of(tone) && !(worst == Tone::Info && tone == Tone::Success) {
            // The state said it was well and something else says it isn't: the word can't stay "Ready".
            if !own {
                word = if worst == Tone::Danger { "Failing".into() } else { "Needs a look".into() };
            }
            tone = worst;
        }
    }
    // Conditions that the generic state doesn't know (RabbitMQ's, Keycloak's...): what they say.
    if word.is_empty() {
        let has_conditions = o["status"]["conditions"].as_array().map(|a| !a.is_empty()).unwrap_or(false);
        match worst {
            Some(Tone::Danger) => word = "Failing".into(),
            Some(Tone::Warning) => word = "Needs a look".into(),
            Some(Tone::Info) => word = "In progress".into(),
            _ if has_conditions => {
                word = "Healthy".into();
                tone = Tone::Success;
            }
            _ => {}
        }
    }
    (tone, if word.is_empty() { "-".into() } else { word })
}

// ---------- External Secrets ----------

/// How the store an external secret reads from is, as far as it could be seen.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Store {
    /// Not read (or not allowed): nothing is said about it.
    Unknown,
    Missing,
    Ready,
    /// Not ready, with what it said (reason and message).
    NotReady(String, String),
}

/// A store's state from its own conditions.
pub(super) fn store_state(o: &Value) -> Store {
    match pod::cond(o, "Ready") {
        Some(c) if c["status"] == "False" => Store::NotReady(text(&c["reason"]), text(&c["message"])),
        Some(c) if c["status"] == "True" => Store::Ready,
        _ => Store::Unknown,
    }
}

/// Why an external secret is how it is: the worst first. `used` are the workloads that use the secret it makes.
pub(super) fn es_causes(o: &Value, now: i64, store: &Store, used: &[String]) -> Vec<Cause> {
    let mut out: Vec<Cause> = vec![];
    let sref = &o["spec"]["secretStoreRef"];
    let store_name = format!("{} {}", if sref["kind"] == "ClusterSecretStore" { "ClusterSecretStore" } else { "SecretStore" }, text(&sref["name"]));
    match pod::cond(o, "Ready") {
        None => out.push(cause(Tone::Info, "Not synced yet", "The operator hasn't looked at it yet. This is usual just after it was made.", "", "")),
        Some(c) if c["status"] != "True" => {
            let (reason, msg) = (text(&c["reason"]), text(&c["message"]));
            let r = text(&c["reason"]);
            let tone = if bad_condition("Ready", &text(&c["status"]), &r) == Some(Tone::Info) { Tone::Info } else { Tone::Danger };
            out.push(from_message("secrets", tone, "Ready", &text(&c["status"]), &reason, &msg));
        }
        Some(_) => {
            let every = super::opsec::seconds(o["spec"]["refreshInterval"].as_str().unwrap_or("1h")).unwrap_or(3600);
            if let Some(t) = pod::time_of(&o["status"]["refreshTime"]).filter(|t| every > 0 && now - t > every * 2 + 300) {
                out.push(cause(Tone::Warning, "It isn't refreshed on time", format!("Last synced {} ago; it should be every {}.", kube::human_duration(now - t), kube::human_duration(every)), "", "Look at the operator's pods (external-secrets) and at the store: a store that is down, or a rate limit, stops the refreshes."));
            }
        }
    }
    match store {
        Store::Missing if !out.iter().any(|c| c.title == "Its store isn't there") => out.push(cause(Tone::Danger, "Its store isn't there", format!("It reads through {store_name}, and the cluster has none by that name."), "", "Make the store, or fix secretStoreRef (name and kind). A SecretStore must be in the same namespace.")),
        Store::NotReady(reason, msg) => {
            let title = explain("secrets", reason, msg).map(|r| format!("Its store isn't ready: {}", r.1.to_lowercase())).unwrap_or_else(|| "Its store isn't ready".into());
            out.push(cause(Tone::Danger, title, format!("It reads through {store_name}, which reports a problem, so nothing is fetched through it."), msg, "Fix the store first: it is in the list of stores below."));
        }
        _ => {}
    }
    if !used.is_empty() && out.iter().any(|c| c.tone != Tone::Info) {
        out.push(cause(Tone::Info, format!("Used by {}", used.join(", ")), "They keep the value the secret had at the last good sync, and get no new one until this works.", "", ""));
    }
    finish(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn title(op: &str, reason: &str, msg: &str) -> String {
        explain(op, reason, msg).map(|r| r.1.to_string()).unwrap_or_default()
    }

    #[test]
    fn rules_fit_what_operators_say() {
        let cases = [
            ("kafka", "NotReady", "Exceeded timeout of 300000ms while waiting for Pods resource shop-kafka-kafka-0 in namespace kafka to be ready", "A broker didn't get ready in time"),
            ("kafka", "InvalidResourceException", "Replication factor: 3 larger than available brokers: 2", "More replicas are asked for than there are brokers"),
            ("kafka", "KafkaUnknownVersion", "Unsupported Kafka.spec.kafka.version: 9.9.9. Supported versions are: [3.8.0]", "That Kafka version isn't supported by this Strimzi"),
            ("kafka", "ReconciliationPaused", "Custom resource reconciliation is paused", "Reconciliation is paused"),
            ("kafka", "NotReady", "Secret \"shop-pass\" not found", "A secret or config map it needs isn't there"),
            ("mongodb", "", "error validating new Spec: missing field", "The spec is refused as invalid"),
            ("mongodb", "", "could not read password for user shop: secret \"shop-pw\" not found", "A user's password secret isn't there"),
            ("rabbitmq", "NoEndpointsAvailable", "", "No node answers"),
            ("rabbitmq", "NotAllPodsReady", "", "Not every node is up yet"),
            ("tekton", "PipelineRunTimeout", "PipelineRun \"build\" failed to finish within \"1h0m0s\"", "The run took longer than its timeout"),
            ("tekton", "CouldntGetPipeline", "Pipeline shop/build can't be found:pipeline.tekton.dev \"build\" not found", "A Pipeline or Task it names can't be found"),
            ("tekton", "Failed", "Tasks Completed: 2 (Failed: 1, Cancelled 0), Skipped: 1", "A task failed"),
            ("tekton", "ParameterMissing", "PipelineRun missing parameters: [url]", "A parameter or workspace it needs isn't given"),
            ("policies", "", "rego_parse_error: unexpected eof token", "The policy code (Rego) doesn't compile"),
            ("policies", "Failed", "failed to substitute variables in context: variable request.object.name not resolved", "A variable in a rule can't be resolved"),
            ("crossplane", "UnhealthyPackageRevision", "cannot resolve package dependencies: package is not compatible", "A dependency can't be met"),
            ("crossplane", "UnhealthyPackageRevision", "cannot pull package: UNAUTHORIZED", "Crossplane can't download the package"),
            ("longhorn", "ReplicaSchedulingFailure", "", "Copies of the data can't be placed on a disk"),
            ("longhorn", "DiskPressure", "the disk has storage available 12 below the minimum", "A disk is nearly full"),
            ("metallb", "", "no available IPs in pool", "No address is left in the pool"),
            ("keycloak", "", "Database connection error: Connection refused", "Keycloak can't use its database"),
            ("keycloak", "", "Waiting for more replicas", "Still starting"),
            ("redis", "", "cluster_state:fail", "The Redis cluster has slots without an owner"),
            // Flux
            ("flux", "GitOperationFailed", "failed to checkout and determine revision: unable to clone 'https://git.example.com/shop.git': authentication required", "Flux can't log in to the source"),
            ("flux", "GitOperationFailed", "ssh: handshake failed: knownhosts: key mismatch", "The server's SSH host key doesn't match"),
            ("flux", "GitOperationFailed", "couldn't find remote ref \"refs/heads/release\"", "The branch or tag isn't in the repository"),
            ("flux", "GitOperationFailed", "unable to clone 'https://git.example.com/shop.git': Get \"https://git.example.com/shop.git/info/refs\": dial tcp: lookup git.example.com: no such host", "Flux can't reach the source"),
            ("flux", "BuildFailed", "kustomize build failed: accumulating resources: accumulation err='accumulating resources from './missing': no such file or directory'", "Kustomize can't build the folder"),
            ("flux", "ReconciliationFailed", "Deployment/shop/web dry-run failed, error: no matches for kind \"Certificate\" in version \"cert-manager.io/v1\"", "A kind isn't known to the cluster yet"),
            ("flux", "ReconciliationFailed", "Job/shop/migrate dry-run failed: Job.batch \"migrate\" is invalid: spec.template: field is immutable", "A field can't be changed in place"),
            ("flux", "HealthCheckFailed", "health check failed after 5m0s: timeout waiting for: [Deployment/shop/web status: 'InProgress']", "Something it applied didn't become ready in time"),
            ("flux", "ArtifactFailed", "Source artifact not found, retrying in 30s", "The source has no artifact yet"),
            ("flux", "DependencyNotReady", "dependency 'flux-system/infra' is not ready", "It waits for something it depends on"),
            ("flux", "UpgradeFailed", "Helm upgrade failed for release shop/web with chart web@1.4.0: timed out waiting for the condition", "The release didn't become ready in time"),
            ("flux", "InstallFailed", "Helm install failed for release shop/web with chart web@1.4.0: rendered manifests contain a resource that already exists. Unable to continue with install", "An object exists that Helm doesn't own"),
            ("flux", "InstallFailed", "Helm install failed for release shop/web with chart web@1.4.0: template: web/templates/deploy.yaml:12:20: executing \"web/templates/deploy.yaml\" at <.Values.image.tag>: nil pointer evaluating interface {}.tag", "The chart's templates fail with the values given"),
            ("flux", "RetriesExceeded", "upgrade retries exhausted", "Flux gave up retrying"),
            ("flux", "ValuesFromError", "could not find \"web-values\" in ConfigMap shop/web-values", "A source of values isn't there"),
            ("flux", "ReconciliationFailed", "decryption failed: failed to decrypt with SOPS: no age identity found", "Flux can't decrypt the secrets in the repository"),
            // External Secrets
            ("secrets", "SecretSyncedError", "could not get secret data from provider: Secret does not exist", "The key isn't in the provider"),
            ("secrets", "SecretSyncedError", "could not get secret data from provider: AccessDeniedException: User is not authorized to perform: secretsmanager:GetSecretValue", "The provider refused the login or the rights"),
            ("secrets", "SecretSyncedError", "could not get ClusterSecretStore \"shared\", ClusterSecretStore.external-secrets.io \"shared\" not found", "Its store isn't there"),
            ("secrets", "SecretSyncedError", "Vault is sealed", "Vault is sealed"),
            ("secrets", "SecretSyncedError", "could not execute template: template: :1:5: executing \"\" at <.pw>: map has no entry", "The template in the ExternalSecret has an error"),
            ("secrets", "SecretSyncedError", "Secret \"web-db\" is not owned by ExternalSecret", "A secret with that name exists and isn't this one's"),
            ("secrets", "SecretSyncedError", "could not get secret data from provider: Get \"https://vault.example.com:8200/v1/secret/data/web\": dial tcp 192.0.2.7:8200: i/o timeout", "The provider can't be reached"),
            ("secrets", "ValidationFailed", "unable to validate store: AccessDenied", "The provider refused the login or the rights"),
        ];
        for (op, reason, msg, want) in cases {
            assert_eq!(title(op, reason, msg), want, "{op} {reason}: {msg}");
        }
        // A run that is going says so, and a count of failed tasks of zero isn't a failure.
        assert_eq!(title("tekton", "Running", "Tasks Completed: 1 (Failed: 0, Cancelled 0), Incomplete: 2, Skipped: 0"), "");
        // Nothing fits: no rule, and the page says what the operator said.
        assert!(explain("kafka", "", "something we have never seen").is_none());
        // The common ones reach every operator's page.
        assert_eq!(title("keycloak", "", "pods \"kc-0\" is forbidden: exceeded quota: shop"), "The namespace is out of quota");
        assert_eq!(title("tekton", "", "back-off restarting failed container"), "A pod keeps crashing");
    }

    #[test]
    fn every_rule_has_its_words() {
        for op in ["kafka", "redis", "mongodb", "rabbitmq", "tekton", "policies", "crossplane", "longhorn", "metallb", "keycloak", "flux", "secrets"] {
            for (any, t, why, _todo) in rules_of(op).iter().chain(COMMON) {
                assert!(!any.is_empty() && !t.is_empty() && !why.is_empty(), "{op}: {t}");
                // Matched on lower case.
                assert!(any.iter().all(|p| *p == p.to_lowercase() || *p == "pauseReconciliation"), "{op}: {any:?} has capitals");
                assert!(why.ends_with('.') && !t.ends_with('.'), "{op}: {t}");
            }
        }
    }

    #[test]
    fn conditions_say_whats_wrong() {
        assert_eq!(bad_condition("Ready", "True", ""), None);
        assert_eq!(bad_condition("Ready", "False", "NotReady"), Some(Tone::Danger));
        assert_eq!(bad_condition("Ready", "False", "Progressing"), Some(Tone::Info));
        assert_eq!(bad_condition("Ready", "Unknown", ""), Some(Tone::Info));
        assert_eq!(bad_condition("NotReady", "True", ""), Some(Tone::Danger));
        assert_eq!(bad_condition("HasErrors", "True", ""), Some(Tone::Danger));
        assert_eq!(bad_condition("HasErrors", "False", ""), None);
        assert_eq!(bad_condition("Warning", "True", ""), Some(Tone::Warning));
        assert_eq!(bad_condition("NoWarnings", "False", ""), Some(Tone::Warning));
        assert_eq!(bad_condition("RollingUpdate", "True", ""), Some(Tone::Info));
        assert_eq!(bad_condition("Succeeded", "False", "Cancelled"), Some(Tone::Info));
        assert_eq!(bad_condition("Succeeded", "False", "Failed"), Some(Tone::Danger));
        assert_eq!(bad_condition("scheduled", "False", "ReplicaSchedulingFailure"), Some(Tone::Danger));
        assert_eq!(bad_condition("toomanysnapshots", "True", ""), Some(Tone::Warning));
        assert_eq!(bad_condition("ReplicationFailure", "True", ""), None);
        assert_eq!(bad_condition("Something", "False", ""), None);
        // A type that ends in Failed or Error says so when true.
        assert_eq!(bad_condition("ReconcileFailed", "True", ""), Some(Tone::Danger));
    }

    fn kafka(conds: Value) -> Value {
        json!({"kind": "Kafka", "metadata": {"namespace": "kafka", "name": "shop-kafka", "creationTimestamp": "2026-12-01T10:00:00Z"}, "status": {"conditions": conds}})
    }

    #[test]
    fn a_failing_object_is_explained_once() {
        // Strimzi says the same under Ready and NotReady: said once.
        let msg = "Exceeded timeout of 300000ms while waiting for Pods resource shop-kafka-kafka-1 in namespace kafka to be ready";
        let o = kafka(json!([{"type": "Ready", "status": "False", "reason": "NotReady", "message": msg}, {"type": "NotReady", "status": "True", "reason": "TimeoutException", "message": msg}]));
        let c = object_causes("kafka", "Kafka", &o, 1_800_000_000, None);
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].title, "A broker didn't get ready in time");
        assert_eq!(c[0].tone, Tone::Danger);
        assert!(c[0].said.contains("shop-kafka-kafka-1") && !c[0].todo.is_empty());
        // Well: nothing to say.
        assert!(object_causes("kafka", "Kafka", &kafka(json!([{"type": "Ready", "status": "True"}])), 1_800_000_000, None).is_empty());
        // No rule: the operator's own words, with the generic way on.
        let o = kafka(json!([{"type": "Ready", "status": "False", "reason": "KafkaStorage", "message": "weird"}]));
        let c = object_causes("redis", "Kafka", &o, 1_800_000_000, None);
        assert_eq!(c[0].title, "Not ready: kafka storage");
        assert_eq!(c[0].said, "weird");
        assert_eq!(c[0].todo, GENERIC_TODO);
        // Just made: in progress, not a problem.
        let o = kafka(json!([{"type": "Ready", "status": "False", "reason": "Progressing"}]));
        let c = object_causes("kafka", "Kafka", &o, 1_800_000_000, None);
        assert_eq!(c.iter().map(|c| c.tone).collect::<Vec<_>>(), vec![Tone::Info]);
        // Waiting is a warning, and the condition that names an error comes before it.
        let o = kafka(json!([{"type": "Ready", "status": "False", "reason": "Unknown", "message": "Waiting for more replicas"}, {"type": "HasErrors", "status": "True", "reason": "Unknown", "message": "Database connection error: refused"}]));
        let c = object_causes("keycloak", "Keycloak", &o, 1_800_000_000, None);
        assert_eq!((c[0].title.as_str(), c[0].tone), ("Keycloak can't use its database", Tone::Danger));
        assert_eq!((c[1].title.as_str(), c[1].tone), ("Still starting", Tone::Warning));
        // Paused by an annotation.
        let mut o = kafka(json!([]));
        o["metadata"]["annotations"] = json!({"strimzi.io/pause-reconciliation": "true"});
        assert_eq!(object_causes("kafka", "Kafka", &o, 1_800_000_000, None)[0].title, "Reconciliation is paused");
    }

    fn pod(ns: &str, name: &str, labels: Value, ready: bool, waiting: Option<&str>, restarts: i64) -> Value {
        let state = match waiting {
            Some(w) => json!({"waiting": {"reason": w}}),
            None => json!({"running": {}}),
        };
        json!({"metadata": {"namespace": ns, "name": name, "labels": labels}, "status": {"phase": "Running", "conditions": [{"type": "Ready", "status": if ready { "True" } else { "False" }}], "containerStatuses": [{"name": "kafka", "ready": ready, "restartCount": restarts, "state": state}]}})
    }

    #[test]
    fn the_pods_behind_an_object() {
        let l = |c: &str, k: &str| json!({"strimzi.io/cluster": c, "strimzi.io/kind": k});
        let pods = vec![
            pod("kafka", "shop-kafka-kafka-0", l("shop-kafka", "Kafka"), true, None, 0),
            pod("kafka", "shop-kafka-kafka-1", l("shop-kafka", "Kafka"), false, Some("CrashLoopBackOff"), 6),
            pod("kafka", "other-kafka-0", l("other", "Kafka"), true, None, 0),
            pod("kafka", "shop-kafka-connect-0", l("shop-kafka", "KafkaConnect"), true, None, 0),
            pod("web", "shop-kafka-kafka-9", l("shop-kafka", "Kafka"), true, None, 0),
        ];
        let refs: Vec<&Value> = pods.iter().collect();
        let o = kafka(json!([{"type": "Ready", "status": "True"}]));
        let mine = pods_behind("kafka", "Kafka", &o, &refs);
        assert_eq!(mine.iter().map(|p| name_of(p)).collect::<Vec<_>>(), vec!["shop-kafka-kafka-0", "shop-kafka-kafka-1"]);
        assert_eq!(pod_cell(&mine), "1/2");
        // The operator says ready; the pods don't: said, and the state follows.
        let c = object_causes("kafka", "Kafka", &o, 1_800_000_000, Some(&mine));
        assert_eq!(c[0].title, "1 of 2 pods isn't ready");
        assert_eq!(c[0].tone, Tone::Danger);
        assert!(c[0].why.contains("shop-kafka-kafka-1: CrashLoopBackOff (restarted 6 times)"), "{}", c[0].why);
        assert_eq!(state_of("kafka", "Kafka", &o, &c).0, Tone::Danger);
        // A topic has no pods of its own.
        assert!(pods_behind("kafka", "KafkaTopic", &o, &refs).is_empty());
        // Well pods say nothing.
        let ok: Vec<&Value> = refs.iter().copied().filter(|p| name_of(p) == "shop-kafka-kafka-0").collect();
        assert!(pod_cause("kafka", &ok).is_none());
        assert_eq!(pod_cell(&[]), "-");
    }

    #[test]
    fn pods_of_other_operators_are_found() {
        let o = |n: &str| json!({"metadata": {"namespace": "data", "name": n}});
        let pods = [
            pod("data", "web-0", json!({"app.kubernetes.io/name": "web", "app.kubernetes.io/component": "rabbitmq"}), true, None, 0),
            pod("data", "mongo-0", json!({"app": "mongo-svc"}), true, None, 0),
            pod("data", "kc-0", json!({"app.kubernetes.io/instance": "kc", "app": "keycloak"}), true, None, 0),
            pod("data", "run-1-build-pod", json!({"tekton.dev/pipelineRun": "run-1", "tekton.dev/pipelineTask": "build"}), true, None, 0),
            pod("crossplane-system", "provider-aws-abc", json!({"pkg.crossplane.io/provider": "provider-aws"}), true, None, 0),
            pod("data", "cache-leader-0", json!({"app": "cache-leader"}), true, None, 0),
        ];
        let refs: Vec<&Value> = pods.iter().collect();
        assert_eq!(pods_behind("rabbitmq", "RabbitmqCluster", &o("web"), &refs).len(), 1);
        assert_eq!(pods_behind("rabbitmq", "Queue", &o("web"), &refs).len(), 0);
        assert_eq!(pods_behind("mongodb", "MongoDBCommunity", &o("mongo"), &refs).len(), 1);
        assert_eq!(pods_behind("keycloak", "Keycloak", &o("kc"), &refs).len(), 1);
        assert_eq!(pods_behind("tekton", "PipelineRun", &o("run-1"), &refs).len(), 1);
        assert_eq!(pods_behind("redis", "RedisCluster", &o("cache"), &refs).len(), 1);
        // A cluster-scoped object finds its pods in any namespace.
        assert_eq!(pods_behind("crossplane", "Provider", &json!({"metadata": {"name": "provider-aws"}}), &refs).len(), 1);
    }

    #[test]
    fn a_failed_tekton_step_is_named() {
        let mut p = pod("data", "run-1-build-pod", json!({"tekton.dev/pipelineRun": "run-1", "tekton.dev/pipelineTask": "build"}), false, None, 0);
        p["status"]["phase"] = json!("Failed");
        p["status"]["containerStatuses"] = json!([{"name": "step-compile", "state": {"terminated": {"exitCode": 2, "reason": "Error"}}}, {"name": "step-test", "state": {"terminated": {"exitCode": 0}}}]);
        assert_eq!(tekton_step(&p).as_deref(), Some("task build, step compile ended with exit code 2"));
        let c = pod_cause("tekton", &[&p]).unwrap();
        assert_eq!(c.said, "task build, step compile ended with exit code 2");
        assert_eq!(pods_not_well(&[&p])[0].status, "Failed: step compile, exit code 2");
        assert_eq!(c.tone, Tone::Danger);
        // A pod of a run that finished well isn't missing.
        let mut done = p.clone();
        done["status"]["phase"] = json!("Succeeded");
        done["status"]["containerStatuses"] = json!([{"name": "step-test", "state": {"terminated": {"exitCode": 0, "reason": "Completed"}}}]);
        assert!(pod_cause("tekton", &[&done]).is_none());
        assert_eq!(pod_cell(&[&done]), "done");
    }

    #[test]
    fn the_operators_own_pods() {
        let pods = [pod("kafka", "strimzi-cluster-operator-7d9", json!({}), false, Some("CrashLoopBackOff"), 9), pod("kafka", "shop-kafka-kafka-0", json!({}), true, None, 0), pod("metallb-system", "speaker-x1", json!({}), true, None, 0), pod("other", "speaker-zz", json!({}), false, Some("CrashLoopBackOff"), 3)];
        let refs: Vec<&Value> = pods.iter().collect();
        let c = operator_cause("kafka", &refs).unwrap();
        assert!(c.why.contains("strimzi-cluster-operator-7d9") && c.tone == Tone::Danger);
        // MetalLB's pods are the ones in its own namespace.
        assert!(operator_cause("metallb", &refs).is_none());
        assert!(operator_cause("redis", &refs).is_none());
    }

    #[test]
    fn longhorn_volumes_and_nodes() {
        let v = |rob: &str| json!({"kind": "Volume", "metadata": {"namespace": "longhorn-system", "name": "pvc-1"}, "spec": {"numberOfReplicas": 3}, "status": {"state": "attached", "robustness": rob}});
        let c = object_causes("longhorn", "Volume", &v("degraded"), 0, None);
        assert_eq!((c[0].tone, c[0].title.as_str()), (Tone::Warning, "Fewer healthy copies than wanted"));
        assert!(c[0].why.contains("3 copies"));
        assert_eq!(object_causes("longhorn", "Volume", &v("faulted"), 0, None)[0].tone, Tone::Danger);
        assert!(object_causes("longhorn", "Volume", &v("healthy"), 0, None).is_empty());
        assert_eq!(state_of("longhorn", "Volume", &v("degraded"), &[]).1, "Attached, degraded");
        // The state shows the worse of the two.
        assert_eq!(state_of("longhorn", "Volume", &v("healthy"), &[]).0, Tone::Success);
        // A node that says Ready but has a full disk isn't called Ready.
        let full = json!({"kind": "Node", "metadata": {"name": "w"}, "status": {"conditions": [{"type": "Ready", "status": "True"}]}});
        let why = [cause(Tone::Warning, "x", "y", "", "")];
        assert_eq!(state_of("longhorn", "Node", &full, &why), (Tone::Warning, "Needs a look".into()));
        let node = json!({"kind": "Node", "metadata": {"namespace": "longhorn-system", "name": "worker-1"}, "spec": {"allowScheduling": true},
            "status": {"conditions": [{"type": "Ready", "status": "True"}], "diskStatus": {"default-disk": {"conditions": [{"type": "Schedulable", "status": "False", "reason": "DiskPressure", "message": "the disk default-disk (/var/lib/longhorn) on the node worker-1 has 8% available"}]}}}});
        let c = object_causes("longhorn", "Node", &node, 0, None);
        assert_eq!(c[0].title, "Disk default-disk: A disk is nearly full");
    }

    #[test]
    fn metallb_pools_and_gatekeeper_templates() {
        let pool = |a: i64, b: i64| json!({"metadata": {"namespace": "metallb-system", "name": "shop"}, "status": {"assignedIPv4": a, "availableIPv4": b}});
        assert_eq!(pool_use(&pool(8, 2)), Some((8, 10)));
        assert_eq!(pool_use(&json!({"status": {}})), None);
        assert_eq!(object_causes("metallb", "IPAddressPool", &pool(10, 0), 0, None)[0].title, "No address is left in the pool");
        assert_eq!(object_causes("metallb", "IPAddressPool", &pool(9, 1), 0, None)[0].tone, Tone::Info);
        assert!(object_causes("metallb", "IPAddressPool", &pool(2, 8), 0, None).is_empty());
        assert_eq!(state_of("metallb", "IPAddressPool", &pool(2, 8), &[]), (Tone::Success, "2 of 10 used".into()));
        let t = json!({"kind": "ConstraintTemplate", "metadata": {"name": "k8sreq"}, "status": {"created": false, "byPod": [{"id": "gk-1", "errors": [{"code": "ingest_error", "message": "Could not compile: rego_parse_error: unexpected token"}]}]}});
        let c = object_causes("policies", "ConstraintTemplate", &t, 0, None);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].title, "The policy code (Rego) doesn't compile");
    }

    #[test]
    fn a_phase_on_its_own_and_a_stuck_start() {
        let m = |phase: &str, msg: &str, created: &str| json!({"kind": "MongoDBCommunity", "metadata": {"namespace": "data", "name": "shop", "creationTimestamp": created}, "status": {"phase": phase, "message": msg}});
        let c = object_causes("mongodb", "MongoDBCommunity", &m("Failed", "Error validating new Spec: bad version", "2026-12-01T10:00:00Z"), 1_900_000_000, None);
        assert_eq!(c[0].title, "The spec is refused as invalid");
        let now = pod::time_of(&json!("2026-12-01T10:05:00Z")).unwrap();
        let c = object_causes("mongodb", "MongoDBCommunity", &m("Pending", "", "2026-12-01T10:00:00Z"), now, None);
        assert_eq!(c[0].tone, Tone::Info);
        let c = object_causes("mongodb", "MongoDBCommunity", &m("Pending", "", "2026-12-01T10:00:00Z"), now + 3600, None);
        assert_eq!(c[0].tone, Tone::Warning);
        assert!(c[0].title.starts_with("Still pending after"));
        // Failing and unknown: the word itself.
        let c = object_causes("mongodb", "MongoDBCommunity", &m("Failed", "", "2026-12-01T10:00:00Z"), now, None);
        assert_eq!(c[0].title, "Failed");
    }

    #[test]
    fn deleting_and_what_holds_it() {
        let mut o = kafka(json!([]));
        o["metadata"]["deletionTimestamp"] = json!("2026-12-01T10:00:00Z");
        o["metadata"]["finalizers"] = json!(["strimzi.io/finalizer"]);
        let now = pod::time_of(&json!("2026-12-01T11:00:00Z")).unwrap();
        let c = object_causes("kafka", "Kafka", &o, now, None);
        assert!(c[0].title.starts_with("Being deleted for 60m") && c[0].said == "strimzi.io/finalizer", "{c:?}");
        // Just asked: not yet.
        assert!(object_causes("kafka", "Kafka", &o, now - 3590, None).is_empty());
    }

    #[test]
    fn an_external_secret_and_its_store() {
        let es = |conds: Value| json!({"metadata": {"namespace": "shop", "name": "web-db"}, "spec": {"refreshInterval": "1h", "secretStoreRef": {"name": "vault", "kind": "ClusterSecretStore"}}, "status": {"conditions": conds, "refreshTime": "2026-12-01T10:00:00Z"}});
        let now = pod::time_of(&json!("2026-12-01T10:30:00Z")).unwrap();
        let used = vec!["web".to_string(), "api".to_string()];
        // Refused by the provider, used by two workloads.
        let o = es(json!([{"type": "Ready", "status": "False", "reason": "SecretSyncedError", "message": "could not get secret data from provider: AccessDeniedException: not authorized to perform secretsmanager:GetSecretValue"}]));
        let c = es_causes(&o, now, &Store::Ready, &used);
        assert_eq!(c[0].title, "The provider refused the login or the rights");
        assert_eq!(c[0].tone, Tone::Danger);
        assert_eq!(c.last().unwrap().title, "Used by web, api");
        // The store is gone: said once, even though the operator said it too.
        let o = es(json!([{"type": "Ready", "status": "False", "reason": "SecretSyncedError", "message": "could not get ClusterSecretStore \"vault\", not found"}]));
        let c = es_causes(&o, now, &Store::Missing, &[]);
        assert_eq!(c.iter().filter(|c| c.title == "Its store isn't there").count(), 1);
        // Ready, but the store says otherwise.
        let o = es(json!([{"type": "Ready", "status": "True"}]));
        let c = es_causes(&o, now, &Store::NotReady("InvalidProviderConfig".into(), "unable to validate store: AccessDenied".into()), &[]);
        assert!(c[0].title.starts_with("Its store isn't ready: "), "{}", c[0].title);
        // Well, in time: nothing. Not looked at yet: only a note. Not known store: nothing about it.
        assert!(es_causes(&o, now, &Store::Ready, &used).is_empty());
        assert!(es_causes(&o, now, &Store::Unknown, &used).is_empty());
        assert_eq!(es_causes(&es(json!([])), now, &Store::Unknown, &used)[0].tone, Tone::Info);
        // Not refreshed for far longer than it should.
        let c = es_causes(&o, now + 3 * 3600, &Store::Ready, &[]);
        assert_eq!((c[0].title.as_str(), c[0].tone), ("It isn't refreshed on time", Tone::Warning));
        assert!(c[0].why.contains("3h") || c[0].why.contains("210m") || c[0].why.contains("ago"), "{}", c[0].why);
        // The store's own conditions.
        let st = |s: &str| json!({"metadata": {"name": "vault"}, "status": {"conditions": [{"type": "Ready", "status": s, "reason": "InvalidProviderConfig", "message": "x"}]}});
        assert_eq!(store_state(&st("True")), Store::Ready);
        assert_eq!(store_state(&st("False")), Store::NotReady("InvalidProviderConfig".into(), "x".into()));
        assert_eq!(store_state(&json!({"status": {}})), Store::Unknown);
    }

    #[test]
    fn a_state_for_conditions_the_generic_one_doesnt_know() {
        let mq = |conds: Value| json!({"kind": "RabbitmqCluster", "metadata": {"namespace": "mq", "name": "shop-mq"}, "status": {"conditions": conds}});
        let well = mq(json!([{"type": "AllReplicasReady", "status": "True"}, {"type": "ClusterAvailable", "status": "True"}]));
        assert_eq!(state_of("rabbitmq", "RabbitmqCluster", &well, &[]), (Tone::Success, "Healthy".into()));
        let sick = mq(json!([{"type": "AllReplicasReady", "status": "False", "reason": "NotAllPodsReady"}]));
        let c = object_causes("rabbitmq", "RabbitmqCluster", &sick, 0, None);
        assert_eq!(state_of("rabbitmq", "RabbitmqCluster", &sick, &c), (Tone::Danger, "Failing".into()));
        // No status at all (a Pipeline, an advertisement): nothing is claimed.
        assert_eq!(state_of("tekton", "Pipeline", &json!({"metadata": {"name": "build"}}), &[]), (Tone::Muted, "-".into()));
        // A run that is going.
        let run = json!({"kind": "PipelineRun", "metadata": {"name": "r"}, "status": {"conditions": [{"type": "Succeeded", "status": "Unknown", "reason": "Running", "message": "Tasks Completed: 1 (Failed: 0, Cancelled 0), Incomplete: 2, Skipped: 0"}]}});
        let c = object_causes("tekton", "PipelineRun", &run, 0, None);
        assert_eq!(state_of("tekton", "PipelineRun", &run, &c), (Tone::Info, "Running".into()));
        assert_eq!(c[0].tone, Tone::Info);
    }
}
