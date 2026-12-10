"""Fixed GIMP 3 batch procedure. The environment carries data for this invocation."""
import json
import os

from gi.repository import Gegl, Gimp, Gio


RUN_MODE = Gimp.RunMode.NONINTERACTIVE


def compose(document, source, width, height):
    image = Gimp.file_load(RUN_MODE, Gio.File.new_for_path(source["background"]))
    if not image or (image.get_width(), image.get_height()) != (width, height):
        raise RuntimeError("Invalid cover background")
    if not image.get_layers()[0].set_name(source["background_name"]):
        raise RuntimeError("Could not name the background layer")

    shade = Gimp.Layer.new(image, "Title contrast", width, height,
                           Gimp.ImageType.RGBA_IMAGE, 92, Gimp.LayerMode.NORMAL)
    if not (image.insert_layer(shade, None, 0) and shade.fill(Gimp.FillType.TRANSPARENT)
            and Gimp.context_set_foreground(Gegl.Color.new("#101820"))
            and Gimp.context_set_gradient_fg_transparent()
            and shade.edit_gradient_fill(Gimp.GradientType.LINEAR, 0, False, 1, 0.2,
                                         True, 0, height - 1, 0, height * 0.40)):
        raise RuntimeError("Could not create the title contrast layer")

    font = Gimp.Font.get_by_name("Sans-serif Bold") or Gimp.context_get_font()
    text = Gimp.TextLayer.new(image, source["title"], font, 59, Gimp.Unit.pixel())
    if not (text and image.insert_layer(text, None, 0)
            and text.set_name("Cover title") and text.set_color(Gegl.Color.new("#ffffff"))
            and text.set_offsets(80, height - 54 - text.get_height())):
        raise RuntimeError("Could not create the title layer")
    if not Gimp.file_save(RUN_MODE, image, document, None):
        raise RuntimeError("Could not save XCF")
    image.delete()


def main(parameters):
    path, width, height = parameters["document"], parameters["width"], parameters["height"]
    document = Gio.File.new_for_path(path)
    source = parameters["create"]
    if source is not None:
        compose(document, source, width, height)

    with open(path, "rb") as native:
        if native.read(9) != b"gimp xcf ":
            raise RuntimeError("Expected an XCF document")
    image = Gimp.file_load(RUN_MODE, document)
    if not image:
        raise RuntimeError("Could not reopen XCF")
    if (image.get_width(), image.get_height()) != (width, height):
        print("cutbot-cover:dimensions", flush=True)
        return

    if source is not None:
        layers = image.get_layers()
        if ([layer.get_name() for layer in layers] != ["Cover title", "Title contrast", source["background_name"]]
                or not all(layer.get_visible() for layer in layers)
                or not isinstance(layers[0], Gimp.TextLayer)
                or layers[0].get_text() != source["title"]
                or (layers[2].get_width(), layers[2].get_height()) != (width, height)):
            raise RuntimeError("Saved XCF does not contain the expected layers")
        title = layers[0]
        positioned, x, y = title.get_offsets()
        if not (positioned and x >= 0 and y >= 0 and 0 < title.get_width() <= width - x
                and 0 < title.get_height() <= height - y):
            print("cutbot-cover:text-layout", flush=True)
            return

    png = Gio.File.new_for_path(parameters["png"])
    if not Gimp.file_save(RUN_MODE, image, png, None):
        raise RuntimeError("Could not export PNG")
    image.delete()
    print("cutbot-cover:ok", flush=True)


main(json.loads(os.environ["CUTBOT_GIMP_COVER_INPUT"]))
