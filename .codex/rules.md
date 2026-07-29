# NianIME 开发规则

## 文档更新
- 每次提交必须同时更新 README.md（如有必要）
- 新增/修改功能时必须同步更新 README.md、CHANGELOG.md、ARCHITECTURE.md 和 DEVELOPMENT.md
- 新增功能时必须同步更新相关文档
- 开发文档（README、CHANGELOG、ARCHITECTURE、DEVELOPMENT 和 ROADMAP）必须与项目实际结构保持一致
- 不等待用户提醒，主动维护文档一致性

## 版本号
- 当前版本 v0.2
- 版本号变更时同步更新 CMakeLists.txt 和 README.md

## 提交规范
- 使用中文提交信息
- 格式：<类型>: <描述>

## 测试
- Python: pytest tools/ngram_builder/tests pyngram/tests -q
- C++: ctest --test-dir build -R ngram-runtime-eval
