FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
ARG TARGETPLATFORM
COPY image/$TARGETPLATFORM/lobbybox /usr/local/bin/
COPY image/$TARGETPLATFORM/LICENSE image/$TARGETPLATFORM/NOTICES /licenses/
ENV LOBBYBOX_LISTEN=0.0.0.0:7878 LOBBYBOX_DATA=/home/nonroot
EXPOSE 7878
USER nonroot
ENTRYPOINT ["/usr/local/bin/lobbybox"]
