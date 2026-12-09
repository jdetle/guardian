# Production image for s10-console (Next.js standalone, served by Bun).
# Build context: services/s10-console/
#   az acr build --file services/s10-console/Dockerfile services/s10-console/

FROM oven/bun:1.3.12-alpine AS builder
WORKDIR /app

COPY package.json ./
RUN bun install

COPY . .
ENV NEXT_TELEMETRY_DISABLED=1
RUN bun run build

FROM oven/bun:1.3.12-alpine AS runner
WORKDIR /app

ENV NODE_ENV=production \
    NEXT_TELEMETRY_DISABLED=1 \
    PORT=8080 \
    HOSTNAME=0.0.0.0

COPY --from=builder /app/.next/standalone ./
COPY --from=builder /app/.next/static ./.next/static
COPY --from=builder /app/content ./content

EXPOSE 8080
HEALTHCHECK --interval=15s --timeout=5s --retries=5 \
    CMD wget -q -O- http://localhost:8080/login >/dev/null 2>&1 || exit 1

USER bun
CMD ["bun", "server.js"]
