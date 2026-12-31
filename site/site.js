for (const button of document.querySelectorAll(".snippet button")) {
    const code = button.closest(".snippet").querySelector("code");
    let reset;
    button.hidden = false;
    button.addEventListener("click", async () => {
        try {
            await navigator.clipboard.writeText(code.textContent);
            button.textContent = "Copied";
        } catch {
            const range = document.createRange();
            range.selectNodeContents(code);
            window.getSelection().removeAllRanges();
            window.getSelection().addRange(range);
            button.textContent = "Select & copy";
        }
        clearTimeout(reset);
        reset = setTimeout(() => { button.textContent = "Copy"; }, 2000);
    });
}

// Fixed daily usage at the rates in cost-controller/controller.example.toml.
// As in billing.rs, costs are integer USD millionths and storage uses a 30-day divisor.
const limit = 25_000_000;
function estimate(days) {
    const storage = Math.ceil(days * 700 * 15_000 / 30);
    const classA = Math.ceil(days * 100_000 * 4_500_000 / 1_000_000);
    const classB = Math.ceil(days * 1_250_000 * 360_000 / 1_000_000);
    return storage + classA + classB;
}

const day = document.querySelector("#day");
const bars = document.querySelector("#bars");
const maximum = estimate(Number(day.max));
const percentage = value => 100 * value / maximum + "%";
document.querySelector(".limit").style.bottom = percentage(limit);
for (let i = 1; i <= day.max; i++) {
    const bar = document.createElement("span");
    bar.style.height = percentage(estimate(i));
    bar.classList.toggle("reached", estimate(i) >= limit);
    bars.append(bar);
}

function update() {
    const days = day.valueAsNumber;
    const cost = estimate(days);
    const reached = cost >= limit;
    Array.from(bars.children).forEach((bar, index) => {
        bar.classList.toggle("future", index >= days);
    });
    day.setAttribute("aria-valuetext", "Day " + days);
    document.querySelector("output").classList.toggle("reached", reached);
    document.querySelector("#amount").textContent = `Day ${days} · $${(cost / 1_000_000).toFixed(2)}`;
    document.querySelector("#status").textContent = reached
        ? "Limit reached. Monitoring leaves public access unchanged."
        : "Below the limit. The controller keeps monitoring.";
}

day.addEventListener("input", update);
update();
document.querySelector("#example").hidden = false;
