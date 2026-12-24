// Hands the chat of the world to One Click 24, which reads the server's output. Every message is
// one line of JSON; the number keeps two equal messages apart.
import { world } from "@minecraft/server";

let count = 0;

function tell(data) {
  count += 1;
  const line = JSON.stringify({ n: count, ...data });
  console.info("OC24CHAT " + line.replace(/[\u007f-\uffff]/g, (c) => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0")));
}

world.afterEvents.chatSend.subscribe((event) => {
  tell({ name: event.sender.name, text: event.message });
});

tell({ ready: true });
