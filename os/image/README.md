# Building the Plutos OS image yourself

Until the first signed image is published, you can build the USB image (an ISO file) on
your own computer. The build runs inside Docker, so nothing is installed on your computer
and no real disk is ever touched: everything happens in files.

There are two kinds of build:

- **A test image with stand-in packages** (`--stub-pikko`). The desktop, assistant and apps
  are replaced by small stand-ins, so the build is quicker and needs nothing but this
  repository. The image starts and reaches its "live system ready" point, but there is no
  real desktop to use. This is what the image tests build.
- **An image with the real packages** (`--local-debs DIR`). You give it a folder of the real
  Plutos packages for 64-bit Intel or AMD PCs. A package is one `.deb` file, the format
  Ubuntu installs programs from; `amd64` in a name is what Linux calls 64-bit Intel and AMD
  processors. This is how a release is built.

## What you need

- **Docker**, running. All commands below run from the top folder of this repository.
- **A 64-bit Intel or AMD computer, or a Mac with Apple silicon.** The image is
  always built for Intel and AMD PCs. On Apple silicon, Docker emulates that kind of
  processor, which works but is much slower.
- **Disk space.** The finished ISO is under 2 GB, but while it is built Docker also holds a
  full unpacked system, the packages and its own build images. This hasn't been measured
  exactly; leave at least 20 GB free to be safe.
- **Time.** This build hasn't been timed. An early, smaller trial took about 15 minutes on a
  4-processor Intel or AMD machine; it compiled none of Plutos's own programs, and this build
  compiles some of them first, so expect longer. Setting up Docker's build images the first
  time adds more. Under emulation on Apple silicon, expect several times as long. Building
  the real packages yourself compiles all of Plutos, which takes longer still.
- **An internet connection.** The build downloads Ubuntu 26.04's packages.

The build needs `--privileged`, because making the image mounts file systems inside the
container.

## Build a test image (stand-in packages)

```sh
os/docker/os-run.sh --privileged os/image/build-iso.sh --stub-pikko \
    --out /work/iso --version 0.0.0 --trim-upto 1
```

This builds the stand-in packages and the real system packages from this repository on its
own, then the image.

## Build an image with the real packages

You need the real packages for Intel and AMD PCs (their names end in `amd64.deb` or
`all.deb`) in one folder. Either:

- download the `deb-amd64` files from a run of the release workflow
  (`.github/workflows/release.yml`), or
- build them yourself on a 64-bit Intel or AMD machine (it builds for the machine's own kind
  of processor only):

  ```sh
  docker build -f os/docker/release-package.Dockerfile \
      --build-arg PIKKO_VERSION=0.0.0 -t pikko-release-pkg .
  mkdir -p os/target/work
  id=$(docker create pikko-release-pkg)
  docker cp "$id:/debs" os/target/work/
  docker rm "$id"
  ```

Put the packages in `os/target/work/debs` (the build sees that folder as `/work/debs`),
then:

```sh
os/docker/os-run.sh --privileged os/image/build-iso.sh --local-debs /work/debs \
    --out /work/iso --version 0.0.0 --trim-upto 1
```

Use the same version as the packages.

## Where the result is

`/work` inside the build is the folder `os/target/work` in your copy of the repository.
With `--out /work/iso`, you get:

- `os/target/work/iso/pikko-os-0.0.0-amd64.iso`, the image
- `os/target/work/iso/SHA256SUMS`, its checksum
- `os/target/work/iso/build-info.txt`, what was built and how big it came out

An image you build yourself is not signed. Only images from the release workflow are.

## If the image is too big

An image must be under 2,000,000,000 bytes. `--trim-upto` chooses how many of the size
savings in `trim-steps.list` are made, in order: step 1 only compresses better, the later
ones leave out things such as documentation. If the image comes out too big, the build stops
and tells you the next number to try:

```sh
os/docker/os-run.sh --privileged os/image/build-iso.sh --stub-pikko \
    --out /work/iso --version 0.0.0 --trim-upto 2
```

## Start the image in QEMU

QEMU is a program that pretends to be a whole computer, so you can start the image without
a USB stick. It runs inside Docker too. `os/docker/os-run.sh` has two kinds of container:
one that builds (the default) and one that starts images in QEMU (`--role run`). The
helpers it uses are in `os/docker/qemu.sh`. QEMU there has no window; it saves pictures of
the screen instead.

To start your image like a USB stick (with Secure Boot on, and without ever writing to the
ISO) and save a picture of the screen every minute for 15 minutes:

```sh
os/docker/os-run.sh --role run bash os/image/boot-screenshot.sh \
    /work/iso/pikko-os-0.0.0-amd64.iso /work/shots
```

The pictures are in `os/target/work/shots`; `greeter.png` is the last one. With stand-in
packages there is no sign-in screen to see; to check that a test image starts, run the boot
test instead. It starts the newest image in `os/target/work/image-tests`, or builds one if
there is none, and passes when the image reports it is ready:

```sh
os/docker/os-run.sh --privileged --both os/docker/image-tests/t_boot.sh
```

To give it your own image, add its path, such as `/work/iso/pikko-os-0.0.0-amd64.iso`,
at the end.

QEMU pretends to be the processor too, so starting takes a few minutes. On a Linux PC whose
processor can run another system directly (KVM, built into Linux; `/dev/kvm` exists when it
is there), put `QEMU_ALLOW_KVM=1` before the command and `--privileged` after
`os/docker/os-run.sh`, so the container can reach `/dev/kvm`. QEMU then uses the processor
directly, which is much faster.

## More

- `build-iso.sh`: the comments at its top list every option.
- `os/docker/image-tests/run.sh`: builds a test image and checks what is in it.
- `os/packaging/build-debs.sh`: builds the system packages that come from `os/`.
