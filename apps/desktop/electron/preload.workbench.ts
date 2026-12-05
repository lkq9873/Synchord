// The only window that owns sessions, and therefore the only one that may drive
// or answer `agentd`. The surface is decided here, by the file the host loads,
// not by anything the page can say about itself.
import { exposeBridge } from "./preload";

exposeBridge("workbench");
