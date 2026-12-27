import { signal, Text, View } from "nsh";
import { asShareError, Share } from "nsh-share";

const share = new Share();
const status = signal("ready");

export function ShareButton() {
  const send = () => {
    share.share({ text: "Look at this" }).then(
      (result) => status.set(result.status),
      (error: unknown) => status.set(asShareError(error).code),
    );
  };

  return (
    <View class="flex-1 gap-3 p-4">
      <Text>{status()}</Text>
      <Text role="button" onPress={send}>Share</Text>
    </View>
  );
}
