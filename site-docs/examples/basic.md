---
title: Share a link
summary: A screen that shares a link and shows the outcome.
---

## The screen

```tsx
import { signal, Text, View } from "nsh";
import { asShareError, Share } from "nsh-share";

const share = new Share();
const message = signal("");

function shareLink() {
  share.shareUri("https://example.com", "Example").then(
    (result) => message.set(result.status === "dismissed" ? "Cancelled" : "Handed over"),
    (error: unknown) => message.set(asShareError(error).code),
  );
}

export function LinkScreen() {
  return (
    <View class="flex-1 gap-3 p-4">
      <Text role="button" onPress={shareLink}>Share the link</Text>
      <Text>{message()}</Text>
    </View>
  );
}
```

On Android and Linux the status is `unavailable` even when the user finishes the share, so this screen says "Handed over" and not "Sent".

The [demo app](https://github.com/SuperNSH/share/blob/master/examples/demo/App.tsx) also shares files and receives items over the memory backend.
