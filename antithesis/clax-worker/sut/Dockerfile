# syntax=docker/dockerfile:1
# The hosted Worker for Antithesis: the bundle `//crates/clax-worker:bundle`
# builds (wasm and JavaScript, the same on every platform), run by the
# wrangler the repository's tests run it with (`wrangler dev --local`:
# miniflare and workerd), its Durable Objects' storage on a volume. Built by
# scripts/build.sh, which stages the bundle and the web UI beside this file.
#
# The Worker is wasm, which Antithesis does not instrument: a run has the
# driver's coverage only.
FROM node:22-bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tini curl jq sqlite3 procps \
    && rm -rf /var/lib/apt/lists/* \
    && npm install -g pnpm@12.3.4
WORKDIR /w
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY wrangler.jsonc config.mjs ./
COPY bundle bundle
COPY web-dist web-dist
ENV WRANGLER_SEND_METRICS=false \
    X_LOCAL_OBSERVABILITY=false \
    CI=1
EXPOSE 8787
VOLUME ["/state"]
ENTRYPOINT ["/usr/bin/tini", "-g", "--"]
CMD ["sh", "-c", "node config.mjs && exec node node_modules/wrangler/bin/wrangler.js dev --local --config /w/wrangler.json --ip 0.0.0.0 --port 8787 --inspector-port 9229 --persist-to /state --show-interactive-dev-session=false --log-level warn"]
