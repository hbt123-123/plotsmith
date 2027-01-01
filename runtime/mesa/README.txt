Mesa3D llvmpipe software OpenGL for Windows x64 (fallback renderer)
====================================================================
These DLLs are copied next to plotsmith-gui.exe on Windows builds. When
opengl32.dll and libgallium_wgl.dll are present beside the executable,
PlotSmith automatically sets GALLIUM_DRIVER=llvmpipe and
LIBGL_ALWAYS_SOFTWARE=1 before creating the window, so the GUI can start on
machines without OpenGL 2.0 hardware drivers (remote desktop, cloud desktop,
GPU-less VMs).

Files:
  opengl32.dll         Mesa OpenGL runtime (llvmpipe)
  libgallium_wgl.dll   Gallium WGL driver
  dxil.dll             DirectX shader compiler used by Mesa

Source: Mesa3D (https://www.mesa3d.org) / mesa-dist-win Windows x64 build.
License: MIT (Mesa 3D). Copyright (C) 1999-2024 Mesa 3D authors / Brian Paul.
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:
The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.
THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
