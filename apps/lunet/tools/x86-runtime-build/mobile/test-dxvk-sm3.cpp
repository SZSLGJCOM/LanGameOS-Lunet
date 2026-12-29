// Run DXVK's D3D9 analysis on the same bytecode passed to dxbc-spirv.
#include <cassert>
#include <cstdlib>
#include <iostream>
#include <iterator>
#include <vector>

#include "src/dxvk/dxvk_include.h"
#include "src/d3d9/d3d9_fixed_function.h"
#include "src/d3d9/d3d9_shader_analysis.h"

void dxvk::Logger::err(const std::string& message) {
  std::cerr << message << '\n';
  std::abort();
}

int main() {
  const std::vector<char> code(std::istreambuf_iterator<char>(std::cin), {});
  dxvk::D3D9ShaderAnalysis shader({code.data(), code.size()}, false);
  assert(shader && shader.GetLength() == code.size());
  assert(shader.GetConstantsInfo().floatCount == 8); // c7 is only used for clipping
  const auto& layout = shader.GetConstantLayout()->getLayout(dxvk::D3D9ConstantType::Float);
  assert(layout.findConstant(1) == 0); // c1 is always read for the color output
  if (shader.GetImmediateConstants().floatCount) {
    assert(!layout.findConstant(7)); // def c7 is folded, never uploaded
  } else {
    assert(layout.findConstant(7) == 1);
  }
}
