# The examples, served: the Go server of examples/live-go with the built
# examples beside it. Build the examples first, then from the repository's
# top folder:
#
#   examples/build.sh
#   docker build -f examples/Dockerfile -t cambrian-examples .
#   docker run --rm -p 8000:8000 cambrian-examples
FROM golang:1.24 AS server
WORKDIR /src
COPY examples/live-go/ .
RUN CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /examples-server .

FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=server /examples-server /examples-server
COPY examples/dist/ /dist/
ENV LISTEN=:8000 FILES=/dist
EXPOSE 8000
ENTRYPOINT ["/examples-server"]
