"""Draw one device companion asset using the gateway's configured Hermes sprite provider."""
from pathlib import Path
import json
import os
import sys
from tempfile import TemporaryDirectory

from PIL import Image
from agent.pet.generate import atlas, imagegen

def prepare_drawing(source, frames):
    with Image.open(source) as im:
        clean = atlas.remove_background(im, threshold=25.0)
    alpha = clean.getchannel("A")
    clear, opaque = alpha.getextrema()
    if clear > 16 or opaque < 220:
        raise ValueError("The background must be transparent and the animal opaque.")
    poses = atlas.extract_strip_frames(clean, frames, method="components", fit=False)
    for pose in poses:
        bounds = pose.getchannel("A").getbbox()
        if not bounds or max(bounds[2] - bounds[0], bounds[3] - bounds[1]) < 96:
            raise ValueError("A pose has too little native detail; draw it larger.")
    return clean


def draw(job):
    target = Path(job["output"]).expanduser()
    frames = job["frames"]
    if target.is_file():
        try:
            prepare_drawing(target, frames)
        except (OSError, ValueError):
            pass  # A damaged earlier result can be replaced by the same job.
        else:
            print(target)
            return
    layout = ("One isolated, full-body portrait." if frames == 1 else
              f"A horizontal animation strip of exactly {frames} separate full-body poses, facing right, "
              "evenly spaced in one row, clear empty vertical gutters, identical body scale and foot baseline.")
    reference = job.get("reference")
    age = "adult" if job["adult"] else "juvenile"
    prompt = (f"An original {age} desktop companion animal: {job['animal']}. {layout} "
              f"Action: {job['action']}. Preserve the reference's identity, markings and palette. "
              "Adapt the movement to this animal's anatomy. Draw only this animal; preserve its identity even if the action names a playmate. "
              "Crisp outlines with detailed full-resolution fur or plumage; match the reference's drawing style. "
              "The animal including white fur is fully opaque. Transparent empty space, no checkerboard, "
              "scene, shadow, labels or other character.")
    provider = imagegen.resolve_provider(require_references=True)
    refs = [Path(reference).expanduser()] if reference else None
    for attempt in range(2):
        paths = imagegen.generate(prompt, provider=provider, reference_images=refs,
                                  aspect_ratio="landscape" if frames > 1 else "square", prefix="companion")
        try:
            clean = prepare_drawing(paths[0], frames)
            break
        except ValueError as error:
            if attempt:
                raise
            prompt += f" The previous composition failed this check: {error}"
    target.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=target.parent) as staging:
        temporary = Path(staging) / target.name
        clean.save(temporary, format="PNG")
        os.replace(temporary, target)
    print(f"{provider.name}: {target}")


if __name__ == "__main__":
    draw(json.load(sys.stdin))
