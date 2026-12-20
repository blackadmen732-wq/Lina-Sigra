"""Factory-startup smoke test; never run in a user's active Blender scene."""
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import time

import bpy

def main():
    if not bpy.app.background:
        raise RuntimeError("Use headless factory-startup Blender")
    cinevora, ply, metadata, out = map(Path, sys.argv[sys.argv.index("--")+1:])
    sys.path[:0] = [str(cinevora.resolve()), str((cinevora/"blendlink/addon").resolve())]
    expected=json.loads(metadata.read_text())
    assert expected["schema"]=="sigra.cinevora.terrain.v1"
    from cinevora_link import core, server
    from blendlink.client import Link
    # Preserve unrelated data and don't work on an active user file.
    if bpy.data.filepath:
        raise RuntimeError("Expected factory-startup scene, not an existing file")
    bpy.ops.object.select_all(action="DESELECT")
    bpy.ops.wm.ply_import(filepath=str(ply.resolve()), forward_axis="NEGATIVE_Y", up_axis="Z")
    terrain=bpy.context.selected_objects[0]
    terrain.name="Sigra terrain"
    assert terrain.type=="MESH"
    assert len(terrain.data.vertices)==expected["vertexCount"]
    assert len(terrain.data.polygons)==expected["faceCount"]
    assert all(len(p.vertices)==3 for p in terrain.data.polygons)
    assert all(p.normal.z>0 for p in terrain.data.polygons)
    # Real Blender mesh is visible to the existing authenticated CINEVORA link.
    with tempfile.TemporaryDirectory(prefix="sigra-cinevora-") as tmp:
        os.environ["CINEVORA_BLENDER_LINK"]=str(Path(tmp)/"link.json")
        core.load_systems()
        s=server.start()
        result={}
        def request():
            try:
                with Link(timeout=8) as conn:
                    result["hello"]=conn.call("hello")
                    result["scene"]=conn.call("scene")
            except Exception as e:
                result["error"]=str(e)
        th=threading.Thread(target=request,daemon=True)
        th.start()
        try:
            deadline=time.monotonic()+12
            while th.is_alive() and time.monotonic()<deadline:
                s.pump()
                time.sleep(.01)
            th.join(.5)
            assert result.get("hello",{}).get("ok"),result
            assert result.get("scene",{}).get("ok"),result
            assert any(o["name"]==terrain.name and o["type"]=="MESH"
                       for o in result["scene"]["objects"]),result
        finally:
            server.stop()
    evidence={"status":"pass","blender":bpy.app.version_string,"vertices":len(terrain.data.vertices),
              "triangles":len(terrain.data.polygons),"treePoints":len(expected["treePoints"]),
              "blendlinkSceneRead":True,"scope":"Terrain mesh geometry and read-only scene verification; tree placements metadata only."}
    out.write_text(json.dumps(evidence,indent=2)+"\n")
    print(json.dumps(evidence))
if __name__=="__main__":
    main()
