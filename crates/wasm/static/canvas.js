// Indexed-to-RGBA presenter: keeps an offscreen native-resolution canvas
// and letterboxes it onto the visible canvas with nearest-neighbour scaling.
export class Presenter {
  constructor(canvas) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.offscreen = document.createElement("canvas");
    this.offscreen.width = 640;
    this.offscreen.height = 480;
    this.offscreenCtx = this.offscreen.getContext("2d");
    this.image = this.offscreenCtx.createImageData(640, 480);
    this.canvas.width = 640;
    this.canvas.height = 480;
  }

  // Expand the framebuffer's palette indices through the 16-entry RGB
  // palette and blit the native-resolution image to the visible canvas.
  present(memory, fbPtr, width, height, palettePtr) {
    // Re-create views on every call: wasm memory may have grown.
    const bytes = new Uint8Array(memory.buffer);
    const palette = bytes.subarray(palettePtr, palettePtr + 16 * 3);
    const pixels = bytes.subarray(fbPtr, fbPtr + width * height);
    // Re-size the offscreen surface (and thus `this.image`) BEFORE the
    // fill loop, or freshly sized dimensions would present a blank frame.
    if (this.offscreen.width !== width || this.offscreen.height !== height) {
      this.offscreen.width = width;
      this.offscreen.height = height;
      this.image = this.offscreenCtx.createImageData(width, height);
    }
    const rgba = this.image.data;
    for (let i = 0, j = 0; i < pixels.length; i++, j += 4) {
      const index = pixels[i] & 15;
      const p = index * 3;
      rgba[j] = palette[p];
      rgba[j + 1] = palette[p + 1];
      rgba[j + 2] = palette[p + 2];
      rgba[j + 3] = 255;
    }
    // Allocate ImageData lazily if the runtime stage dimensions change.
    this.offscreenCtx.putImageData(this.image, 0, 0);
    // Pixel-art scaling: keep the crisp indexed look when CSS scales it.
    this.ctx.imageSmoothingEnabled = false;
    this.ctx.drawImage(this.offscreen, 0, 0, this.canvas.width, this.canvas.height);
  }
}
