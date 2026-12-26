# Remote servers

The first version works over ssh, see [REMOTE.md](../REMOTE.md). Open:

- Sessions that go on while the laptop is offline. This needs a daemon on the server.
- The browser and debugger tools for agents on a server. The browser of the person reaches `localhost` there.
- Models at `localhost` of the laptop without a line in the ssh settings.
- arm64, macOS and Windows servers.
- A dev container on a server.
- A real server with a slow line. Only a container on the same machine was tried.
