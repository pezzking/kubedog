# Security

Kubedog is opened on live clusters, often with wide rights. If you find a way it could leak something, change a
cluster without asking, or be tricked into either, please report it privately.

## Reporting a vulnerability

Use GitHub's private reporting: on this repository, **Security > Report a vulnerability**
(https://github.com/pezzking/kubedog/security/advisories/new). Only the maintainer sees it.

Please don't open a public issue for it, and don't include real cluster names, hosts, tokens or secret values in
the report: made-up ones are enough to show the problem.

Useful to say: the Kubedog version (Settings > About), your system, what you did, what happened, and what you
expected.

## What to expect

This is a small project without a fixed response time. Reports are read, answered in the advisory, and fixed in
a new release; the release notes say what was fixed once a fix is out.

## Which versions get fixes

Only the newest release. Kubedog tells you when a newer one is out (Settings > About shows your version).
