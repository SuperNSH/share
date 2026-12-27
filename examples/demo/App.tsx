import { mount, signal, Text, View } from "nsh";
import { writeFile } from "fs/promises";
import { homedir } from "os";
import {
  asShareError,
  ReceiveSharingIntent,
  rustBackend,
  Share,
  type ShareBackend,
  type SharedMedia,
} from "nsh-share";
import { memoryBackend } from "nsh-share/memory";

const fake = memoryBackend({
  canReceive: true,
  initialMedia: [{ path: "/tmp/inbox/cold-start.png", kind: "image", mimeType: "image/png" }],
});

function sides(backend: ShareBackend) {
  return { share: new Share({ backend }), receive: new ReceiveSharingIntent({ backend }) };
}

const real = sides(rustBackend());
const pretend = sides(fake);
const faked = signal(false);
const status = signal("ready");
const received = signal<SharedMedia[]>([]);

function current() {
  return faked() ? pretend : real;
}

function fail(error: unknown): void {
  status.set(asShareError(error).code);
}

function showInitial(): void {
  void current()
    .receive.getInitialMedia()
    .then((media) => received.set([...media, ...received()]), fail);
}

function report(name: string, call: Promise<{ status: string }>): void {
  call.then((result) => status.set(`${name} share ${result.status}`), fail);
  if (faked()) fake.deliverShare({ raw: "", status: "success" });
}

function shareText(): void {
  status.set("sharing text");
  report("text", current().share.share({ text: "Shared from the nsh-share demo" }));
}

function shareLink(): void {
  status.set("sharing a link");
  report("link", current().share.shareUri("https://nsh.dev", "Native Shell"));
}

async function shareFile(): Promise<void> {
  status.set("sharing a file");
  const path = faked() ? "/tmp/inbox/report.txt" : `${homedir()}/report.txt`;
  if (!faked()) await writeFile(path, "A report from the nsh-share demo");
  report("file", current().share.shareFiles([{ path, mimeType: "text/plain" }], "A report"));
}

function receiveNext(): void {
  status.set("waiting for a share");
  current().receive.receive().then(
    (media) => {
      status.set(`received ${media.kind}`);
      received.set([media, ...received()]);
    },
    fail,
  );
  if (faked()) {
    fake.deliverMedia({ path: `/tmp/inbox/new-${received().length + 1}.png`, kind: "image", mimeType: "image/png" });
  }
}

function toggle(): void {
  current().share.cancel();
  current().receive.stop();
  faked.set(!faked());
  received.set([]);
  status.set("ready");
  showInitial();
}

showInitial();

const button = "rounded-(--radius) bg-muted px-3 py-2";

function App() {
  return (
    <View class="flex-1 gap-3 p-4">
      <Text testID="title" class="text-foreground">nsh-share demo</Text>
      <Text testID="status" class="text-foreground">{status()}</Text>
      <Text testID="share-text" role="button" onPress={shareText} class={button}>
        Share text
      </Text>
      <Text testID="share-link" role="button" onPress={shareLink} class={button}>
        Share a link
      </Text>
      <Text testID="share-file" role="button" onPress={() => void shareFile().catch(fail)} class={button}>
        Share a file
      </Text>
      <Text testID="receive" role="button" onPress={receiveNext} class={button}>
        Receive a share
      </Text>
      <Text testID="backend" role="button" onPress={toggle} class={button}>
        {faked() ? "Using the fake backend" : "Using the system"}
      </Text>
      <Text class="text-foreground">Received</Text>
      <View class="gap-1">
        {received().map((media) => (
          <Text class="text-foreground">{`${media.kind} · ${media.path}`}</Text>
        ))}
      </View>
    </View>
  );
}

mount(App);
