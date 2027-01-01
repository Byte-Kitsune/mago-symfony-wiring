# Everything tools/*.sh needs; started by tools/docker.sh.
FROM docker:cli AS docker

FROM ubuntu:24.04
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        ca-certificates composer curl gcc gh git libc6-dev php-cli php-curl php-mbstring php-xml python3 python3-venv rustup unzip \
    && rm -rf /var/lib/apt/lists/*
COPY --from=docker /usr/local/bin/docker /usr/local/bin/docker
# Pushes use the GitHub CLI login, also when the checkout was cloned over SSH.
RUN git config --system credential.https://github.com.helper '!gh auth git-credential' \
    && git config --system --add url.https://github.com/.insteadOf git@github.com: \
    && git config --system --add url.https://github.com/.insteadOf ssh://git@github.com/
