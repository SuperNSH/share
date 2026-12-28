import { mount, platform, Scroll, signal, Text, View } from "nsh";
import { mkdir, writeFile } from "fs/promises";
import process from "process";
import { asShareError, ReceiveSharingIntent, Share, type ShareResult } from "nsh-share";

const share = new Share();
const receive = new ReceiveSharingIntent();
const lines = signal<string[]>([]);

function report(line: string): void {
  console.log(`SHARETEST ${line}`);
  lines.set([line, ...lines()]);
}

async function attempt(name: string, run: () => Promise<unknown>): Promise<void> {
  try {
    report(`${name} ${JSON.stringify(await run())}`);
  } catch (error: unknown) {
    report(`${name} ${asShareError(error).code}`);
  }
}

async function outcome(name: string, run: () => Promise<ShareResult>): Promise<void> {
  try {
    const result = await run();
    report(`${name} ${result.status}`);
    report(`${name} raw ${result.raw}`);
  } catch (error: unknown) {
    report(`${name} ${asShareError(error).code} ${String(error)}`);
  }
}

async function shareFiles(): Promise<ShareResult> {
  const root = `${process.dataDir}/probe`;
  await mkdir(root, { recursive: true });
  const first = `${root}/probe-one.txt`;
  const second = `${root}/probe-two.txt`;
  await writeFile(first, "one");
  await writeFile(second, "two");
  return share.share({
    files: [{ path: first }, { path: second }],
    fileNameOverrides: ["../../escape.txt", ""],
    title: "Files",
  });
}

async function cancelled(): Promise<ShareResult> {
  const call = share.share({
    text: "cancel-me",
    uri: "https://nsh.dev",
    subject: "Subject",
    title: "Title",
    sharePositionOrigin: { x: 10, y: 10, width: 40, height: 40 },
  });
  setTimeout(() => share.cancel(), 4000);
  return call;
}

function command(word: string): void {
  if (word === "cmd:share-text") void outcome("share-text", () => share.share({ text: "from-share", title: "Probe" }));
  if (word === "cmd:share-files") void outcome("share-files", shareFiles);
}

async function listen(): Promise<void> {
  for (;;) {
    try {
      const media = await receive.receive();
      report(`received ${JSON.stringify(media)}`);
      command(media.path);
    } catch (error: unknown) {
      report(`receive ${asShareError(error).code}`);
      return;
    }
  }
}

async function main(): Promise<void> {
  report(`os ${platform.os}`);
  await attempt("available", () => share.isAvailable());
  await attempt("can-receive", () => receive.canReceive());
  await attempt("initial", () => receive.getInitialMedia());
  report("ready");
  await listen();
}

void main();

function App() {
  return (
    <View class="flex-1 gap-2 p-4">
      <Text testID="cancel" role="button" onPress={() => void outcome("cancelled", cancelled)} class="rounded-(--radius) bg-muted px-3 py-2">
        Share and cancel
      </Text>
      <Scroll class="flex-1">
        {lines().map((line) => (
          <Text class="text-foreground">{line}</Text>
        ))}
      </Scroll>
    </View>
  );
}

mount(App);
