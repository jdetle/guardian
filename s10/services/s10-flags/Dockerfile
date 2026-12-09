FROM ghcr.io/open-feature/flagd:v0.11.1
COPY flags/production.flags.json /etc/flagd/flags.json
COPY snapshot/flags.json /etc/flagd/snapshot.json
EXPOSE 8013 8014
CMD ["start", "--port", "8013", "--uri", "file:/etc/flagd/flags.json"]
