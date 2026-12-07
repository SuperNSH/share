import { mount, signal, Text, View } from "nsh";
import { asShareError, ReceiveSharingIntent, Share, type SharedMedia } from "nsh-share";
import { memoryBackend } from "nsh-share/memory";

const backend = memoryBackend({
  canReceive: true,
  initialMedia: [
    { path: "/tmp/inbox/cold-start.png", kind: "image", mimeType: "image/png" },
  ],
});
const share = new Share({ backend });
const receive = new ReceiveSharingIntent({ backend });
const status = signal("ready");
const received = signal<SharedMedia[]>([]);

void receive.getInitialMedia().then(
  (media) => received.set(media),
  () => received.set([]),
);

function fail(error: unknown): void {
  status.set(asShareError(error).code);
}

function shareText(): void {
  status.set("sharing text");
  share.share({ text: "Shared from the nsh-share demo" }).then(
    (result) => status.set(`text share ${result.status}`),
    fail,
  );
  backend.deliverShare({ raw: "", status: "success" });
}

function shareLink(): void {
  status.set("sharing a link");
  share.shareUri("https://nsh.dev", "Native Shell").then(
    (result) => status.set(`link share ${result.status}`),
    fail,
  );
  backend.deliverShare({ raw: "", status: "dismissed" });
}

function shareFile(): void {
  status.set("sharing a file");
  share
    .shareFiles([{ path: "/tmp/inbox/report.pdf", mimeType: "application/pdf" }], "A report")
    .then(
      (result) => status.set(`file share ${result.status}`),
      fail,
    );
  backend.deliverShare({ raw: "", status: "success" });
}

function receiveNext(): void {
  status.set("waiting for a share");
  receive.receive().then(
    (media) => {
      status.set(`received ${media.kind}`);
      received.set([media, ...received()]);
    },
    fail,
  );
  backend.deliverMedia({
    path: `/tmp/inbox/new-${received().length + 1}.png`,
    kind: "image",
    mimeType: "image/png",
  });
}

function App() {
  return (
    <View class="flex-1 gap-3 p-4">
      <Text testID="title" class="text-foreground">nsh-share demo</Text>
      <Text testID="status" class="text-foreground">{status()}</Text>
      <Text testID="share-text" role="button" onPress={shareText} class="rounded-(--radius) bg-muted px-3 py-2">
        Share text
      </Text>
      <Text testID="share-link" role="button" onPress={shareLink} class="rounded-(--radius) bg-muted px-3 py-2">
        Share a link
      </Text>
      <Text testID="share-file" role="button" onPress={shareFile} class="rounded-(--radius) bg-muted px-3 py-2">
        Share a file
      </Text>
      <Text testID="receive" role="button" onPress={receiveNext} class="rounded-(--radius) bg-muted px-3 py-2">
        Receive a share
      </Text>
      <Text class="text-foreground">Received</Text>
      <View class="gap-1">
        {received().map((media) => (
          <Text key={media.path} class="text-foreground">
            {`${media.kind} · ${media.path}`}
          </Text>
        ))}
      </View>
    </View>
  );
}

mount(App);
