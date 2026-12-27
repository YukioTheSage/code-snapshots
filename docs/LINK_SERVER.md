# Run your own server for linked computers

`codelapse link` lets agents on several computers know of each other. The computers meet on a small
server. How to link a project is in the
[CLI Guide](../cli/README.md#agents-on-several-computers). This page is for the one who runs the server.

## What you need

- One machine that all others can reach, with `codelapse` on it. It can be one of the computers that
  are linked, but then the others hear nothing new while it is off.
- One open port, 7420 if you do not choose another.
- Little else. With one link of 10,000 files of 8 MB together, the server kept 0.4 MB. It
  keeps the list of files, and the content only of files that differ.

```sh
codelapse link serve --port 7420 --data /srv/codelapse
```

| Option | For |
| --- | --- |
| `--port`, `--bind` | Where it listens. Without `--bind`, on all networks of the machine |
| `--data` | Its folder. Without it, `server` in the folder that CodeLapse has for you |
| `--address` | What it shows as its address, if others reach it by another one |
| `--max-mb` | Room for each linked project, 1000 if you say nothing |

It shows one line with its `address`, and runs until you stop it. Start it again with the same
`--data`, and the address and all links stay as they are.

## Reach it

**In one network**, at home or in an office, the address that it shows works. The firewall of the
machine has to let the port through.

**With a private network** such as Tailscale or WireGuard, give the address there:
`--address http://<address in that network>:7420`. Then nothing is open to the internet. This is the simplest
way for people in different places.

**Over the internet**, put a web server with a certificate in front, which passes requests on to
port 7420. Run CodeLapse with `--bind 127.0.0.1 --address https://link.example.com`. The web server has to

- allow requests of up to 64 MB,
- wait at least 60 seconds for an answer, as CodeLapse answers when there is news.

If your certificate is not from a public authority, name it in `SSL_CERT_FILE` on each computer.

CodeLapse encrypts everything by itself, so plain `http://` does not show your code to anybody. It does show
that you use it, when, and how much is sent.

## Who can use it

- The part of the address after `#` is the key of the server. With it, anybody can start a link there. Give
  it only to those who should.
- Whoever joins a link does not need that key. The code of the link has a permit for that one link.
- The server can read neither. Someone who takes over the machine gets encrypted files, and could
  delete them or hold them back.
- To make all permits worthless, stop the server, delete the file `key` in its folder and start
  it again. All links then have to be made again.

## What is in its folder

- There is a folder for each link in `rooms`. The names say nothing, so you cannot tell whose it is.
- **No backup is needed.** If the folder is lost but `key` is still there, the computers send all again.
- A computer that leaves a link takes what it sent with it. If all of them just stop using it, delete the folder of
  the link by its age.

## Limits

One link can have 50 computers. One file can have 10 MB. The server takes 2,000 connections at a time,
and each computer that is working needs one or two.

**Not tried yet:** a server with many links at once, and one on Windows or macOS.
