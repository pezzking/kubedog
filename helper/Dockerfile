FROM alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f
RUN apk add --no-cache ca-certificates curl openssl bind-tools tcpdump iproute2 iputils netcat-openbsd mtr socat jq conntrack-tools nftables ethtool iperf3 \
    && apk info -v | sort > /etc/kubedog-packages
ARG VERSION
RUN test -n "$VERSION" && echo "$VERSION" > /etc/kubedog-helper-version
ENV HOME=/tmp
WORKDIR /tmp
USER 65532:65532
CMD ["/bin/sh"]
