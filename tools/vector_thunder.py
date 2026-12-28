"""Ship flashes and the two independent energy-column timelines."""
from .export_room import u16
from .export_swing import bitmap_fill
from .vector_shapes import compose


def register(art):
    movie, pack = art.movie, art.pack
    clip = art.ui.symbols["ThunderHeadMoln"]
    # Keep the Flash pivot at the centre so the two deck sockets can turn
    # and scale their flashes independently without displacing the halo.
    frames = [[bitmap_fill(movie, obj) for _, obj in movie.layers(clip, frame)]
              for frame in range(1, u16(art.ui.sprites[clip][2:]) + 1)]
    sides = [0, 0]
    for frame in frames:
        for _, image, (a, b, c, d, x, y) in frame:
            w, h, _ = pack.images[image]
            if (a, b, c, d) != (1., 0., 0., 1.):
                raise ValueError("rotated lightning source")
            sides[0] = max(sides[0], -x, x + w)
            sides[1] = max(sides[1], -y, y + h)
    offset = (1., 0., 0., 1., *sides)
    for i, frame in enumerate(frames):
        key = f"creatures/thunder_bolt/{i}"
        pack.roots[key] = pack.node([(op, image, compose(offset, m)) for op, image, m in frame])
        pack.sizes[key] = tuple(int(2 * side) for side in sides)

    (_, body), = movie.layers(art.ui.symbols["visualStolp"], 1)
    for state, name in enumerate(("live", "spent"), 1):
        light, = (layer for _, layer in movie.layers(body.number, state) if layer.effect == "blend 4")
        for i in range(1, u16(art.ui.sprites[light.number][2:]) + 1):
            center = compose((1., 0., 0., 1., 82., 442.), light.matrix)
            layers = movie.layers(light.number, i)
            # Empty frames in the rest interval intentionally clear the canvas.
            pack.roots[f"reactor/{name}/{i:03}"] = pack.node([
                (1, movie.node(layer.number, 1, layer.ratio, layer.color), compose(center, layer.matrix))
                for _, layer in layers])
