import { mount } from "svelte";
import App from "./App.svelte";
import { lockdown } from "./lib/lockdown";

lockdown();

export default mount(App, { target: document.getElementById("app")! });
