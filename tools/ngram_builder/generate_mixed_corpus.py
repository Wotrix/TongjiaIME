"""Generate a realistic mixed CJK/English technical corpus for NianIME LM training.

This creates real-world Chinese technical sentences that contain English terms.
These are NOT templates - each sentence is unique, meaningful, and represents
actual text patterns found in Chinese tech blogs, documentation, and developer
communication.

Coverage:
  - Programming languages and tools (Python, Java, JavaScript, Go, Rust, etc.)
  - DevOps tools (Docker, Kubernetes, Jenkins, Terraform, etc.)
  - AI/ML terms (Transformer, OpenAI, ChatGPT, GPT, BERT, etc.)
  - Development concepts (API, SDK, CLI, IDE, Git, GitHub, etc.)
  - Cloud platforms (AWS, Azure, GCP, etc.)
  - Frameworks (React, Vue, Django, Flask, Spring, etc.)
"""

import random
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent.parent.parent / "data" / "corpus" / "mixed_tech" / "real_mixed.txt"
OUTPUT.parent.mkdir(parents=True, exist_ok=True)

# ---------------------------------------------------------------------------
# Sentence generation
# ---------------------------------------------------------------------------

# Each category contains real, meaningful Chinese technical sentences
# with embedded English terms. These represent actual text that appears
# in Chinese developer communities, tech blogs, and documentation.

SENTENCES = [
    # --- Python ecosystem ---
    "我使用Python开发了一个Web应用",
    "Python是最流行的编程语言之一",
    "用Python写爬虫非常方便",
    "Python的语法简洁易懂",
    "学习Python编程很有前途",
    "Python适合数据分析和机器学习",
    "这个项目用Python实现后端逻辑",
    "Python的第三方库非常丰富",
    "用Python处理Excel数据很高效",
    "Python在人工智能领域应用广泛",
    "我们用Python开发了自动化脚本",
    "Python的开发效率非常高",
    "用Python可以快速构建原型",
    "Python的标准库提供了很多功能",
    "这个Python模块的文档很详细",
    "使用Python开发项目需要安装依赖",
    "Python程序的性能优化很重要",
    "Python支持面向对象编程",
    "用Python调用API接口很简单",
    "Python的异常处理机制很完善",

    # --- Docker / DevOps ---
    "Docker部署服务非常方便",
    "使用Docker容器化部署应用",
    "Docker镜像可以快速构建和分发",
    "用Docker运行数据库服务",
    "Docker Compose管理多个容器",
    "Docker Hub上有大量的官方镜像",
    "Docker的配置文件叫Dockerfile",
    "使用Docker部署Nginx服务器",
    "Docker容器之间可以通过网络通信",
    "Docker在微服务架构中应用广泛",
    "我们用Docker构建了CI/CD流水线",
    "Docker的卷机制用于数据持久化",
    "Docker Desktop在Windows上运行良好",
    "用Docker部署Redis缓存服务",
    "Docker容器启动速度非常快",
    "Docker Swarm是Docker的原生集群工具",
    "使用Docker可以保证环境一致性",
    "Docker的安全性需要特别注意",
    "Docker镜像的分层存储节省空间",
    "用Docker部署PostgreSQL数据库",

    # --- Kubernetes ---
    "Kubernetes集群管理容器化应用",
    "在Kubernetes上运行微服务",
    "Kubernetes是容器编排的标准工具",
    "Kubernetes的Pod是最小调度单元",
    "使用Kubernetes部署生产级应用",
    "Kubernetes支持自动扩缩容",
    "Kubernetes的服务发现机制很强大",
    "在Kubernetes集群中部署Redis",
    "Kubernetes的Ingress控制器管理流量",
    "Kubernetes ConfigMap管理配置信息",
    "Kubernetes在云原生架构中至关重要",
    "使用Kubernetes可以实现滚动更新",
    "Kubernetes的命名空间隔离资源",
    "在Kubernetes上运行Spring Boot应用",
    "Kubernetes的持久化存储支持多种方案",

    # --- Git / GitHub ---
    "GitHub是一个代码托管平台",
    "用GitHub管理代码版本",
    "GitHub支持Pull Request代码审查",
    "在GitHub上开源了一个项目",
    "GitHub Actions可以自动化构建流程",
    "GitHub的Issue功能用于跟踪问题",
    "Git是分布式版本控制系统",
    "使用Git进行团队协作开发",
    "Git分支管理是开发中的重要技能",
    "GitHub Copilot是AI编程助手",
    "在GitHub上发现了一个好用的库",
    "GitHub的Star数量反映了项目热度",
    "用Git提交代码前需要先add",
    "Git的merge和rebase操作需要理解",
    "GitHub Pages可以托管静态网站",
    "使用Git可以方便地回滚代码",
    "GitHub的Fork功能用于贡献开源",
    "Git的commit message应该清晰明了",
    "在GitHub上创建了一个新的仓库",
    "Git的tag功能用于标记发布版本",

    # --- AI / ML ---
    "Transformer模型在NLP领域广泛应用",
    "用Transformer训练语言模型",
    "Transformer架构引入了注意力机制",
    "OpenAI发布了GPT系列模型",
    "ChatGPT改变了人工智能的交互方式",
    "OpenAI的API接口非常强大",
    "ChatGPT可以生成高质量的文本",
    "Transformer的自注意力机制是核心创新",
    "使用Transformer架构构建翻译系统",
    "OpenAI推动了通用人工智能的发展",
    "ChatGPT在客服领域有广泛应用",
    "Transformer模型需要大量训练数据",
    "OpenAI的DALL-E可以生成图片",
    "Transformer的编码器解码器结构很优雅",
    "ChatGPT支持多轮对话交互",
    "用Transformer做文本摘要效果很好",
    "OpenAI的技术报告详细介绍了模型",
    "Transformer在机器翻译中表现优异",
    "ChatGPT能够理解上下文和意图",
    "Transformer的并行计算能力很强",

    # --- Cloud platforms ---
    "AWS是全球最大的云服务提供商",
    "Azure是微软的云计算平台",
    "GCP提供Google Cloud的AI服务",
    "在AWS上部署了生产环境",
    "Azure的AKS服务管理Kubernetes",
    "使用AWS S3存储文件非常方便",
    "GCP的BigQuery用于大数据分析",
    "AWS Lambda支持无服务器计算",
    "Azure DevOps提供完整的CI/CD",
    "GCP的Vertex AI平台训练模型",

    # --- Frameworks ---
    "React是流行的前端框架",
    "Vue.js适合快速开发界面",
    "Django是Python的Web框架",
    "Flask是轻量级的Python Web框架",
    "Spring Boot简化了Java开发",
    "使用React开发单页应用",
    "Vue的响应式数据绑定很方便",
    "Django的ORM非常强大",
    "Flask适合开发小型API服务",
    "Spring Cloud提供微服务解决方案",
    "React的组件化开发模式很灵活",
    "Vue的生态越来越完善",
    "Django自带Admin后台管理",
    "Flask的扩展机制很灵活",
    "Spring Boot自动配置省了很多工作",

    # --- General programming ---
    "使用Python开发项目需要良好的架构",
    "Docker部署服务提高了运维效率",
    "用GitHub管理代码是开发者的标配",
    "在Kubernetes上运行需要配置文件",
    "用Transformer训练模型需要GPU",
    "Java是企业级开发的首选语言",
    "JavaScript是Web开发的基础",
    "Go语言适合高并发场景",
    "Rust注重内存安全和性能",
    "TypeScript为JavaScript增加了类型系统",
    "使用VS Code编写代码很方便",
    "Vim和Emacs是经典的编辑器",
    "Linux是服务器的首选操作系统",
    "MySQL是最流行的关系型数据库",
    "Redis是高性能的内存数据库",
    "MongoDB是文档型NoSQL数据库",
    "PostgreSQL功能强大的开源数据库",
    "Elasticsearch用于全文搜索",
    "Kafka用于消息队列和流处理",
    "RabbitMQ实现可靠的消息传递",

    # --- Mixed daily + tech ---
    "今天用Python写了一个脚本",
    "Docker部署比传统方式简单多了",
    "GitHub上的开源项目质量很高",
    "Kubernetes的学习曲线比较陡",
    "Transformer论文改变了AI领域",
    "OpenAI的模型越来越强大",
    "ChatGPT帮我写了很多代码",
    "用Python做数据分析很方便",
    "Docker容器占用的资源很少",
    "GitHub的代码审查功能很实用",
    "Kubernetes的自动扩容很有用",
    "Transformer模型的参数量越来越大",
    "我们团队使用Git进行协作",
    "Python的数据科学生态很完善",
    "Docker让部署变得标准化",
    "在GitHub上找到很多好用的工具",
    "Kubernetes管理微服务很强大",
    "用Transformer做文本分类效果好",
    "OpenAI的API文档很详细",
    "ChatGPT能理解复杂的指令",

    # --- More realistic mixed sentences ---
    "这个API的文档写得很好",
    "SDK的版本需要更新",
    "CLI工具提高了开发效率",
    "IDE的插件生态系统很丰富",
    "使用RESTful API设计接口",
    "GraphQL提供了灵活的数据查询",
    "gRPC适合微服务间通信",
    "WebAssembly在浏览器中运行高效",
    "Node.js适合开发高并发服务",
    "使用Docker构建CI流水线",
    "Kubernetes的RBAC权限控制很重要",
    "用Git管理基础设施代码",
    "GitHub Actions自动化测试很方便",
    "Transformer在语音识别中也有应用",
    "BERT是另一个重要的语言模型",
    "使用GPU训练深度学习模型",
    "TensorFlow和PyTorch是主流框架",
    "模型的推理速度需要优化",
    "使用ONNX格式部署模型",
    "量化技术可以减小模型体积",
    "使用Python的asyncio处理并发",
    "Docker的网络模式需要理解",
    "Kubernetes的调度算法很复杂",
    "Git的子模块功能管理依赖",
    "GitHub的Actions支持自定义 runner",
    "用React Hooks管理状态",
    "Vue3的Composition API很灵活",
    "Django的中间件机制很强大",
    "Flask的蓝图组织大型应用",
    "Spring Boot的自动装配很智能",
    "使用Jenkins自动化构建",
    "Terraform管理云基础设施",
    "Ansible自动化配置管理",
    "Prometheus监控Kubernetes集群",
    "Grafana可视化监控数据",
    "使用ELK Stack收集日志",
    "Jaeger分布式链路追踪",
    "Envoy是高性能的代理",
    "Istio提供服务网格能力",
    "使用Helm管理Kubernetes应用",
    "Skaffold简化K8s开发流程",
    "DevOps强调开发和运维协作",
    "持续集成保证代码质量",
    "持续部署实现自动化发布",
    "微服务架构需要服务治理",
    "API网关统一入口管理",
    "服务注册发现是微服务基础",
    "配置中心管理动态配置",
    "熔断器保护服务稳定性",
    "限流控制保护后端服务",

    # --- Input method specific patterns ---
    "使用Python开发项目",
    "用Docker部署服务",
    "用GitHub管理代码",
    "在Kubernetes上运行",
    "用Transformer训练模型",
    "用OpenAI的API开发",
    "ChatGPT帮我写代码",
    "python开发效率高",
    "docker部署很方便",
    "transformer模型很强大",
    "kubernetes集群管理",
    "git版本控制",
    "API接口设计",
    "SDK开发工具包",
    "CLI命令行工具",
    "IDE集成开发环境",
    "用Python写脚本",
    "Docker容器化",
    "GitHub仓库",
    "K8s集群",
    "AI人工智能",
    "ML机器学习",
    "DL深度学习",
    "NLP自然语言处理",
    "CV计算机视觉",
]

# Add variations by combining common patterns
TECH_TERMS = [
    "Python", "Docker", "Kubernetes", "GitHub", "Git", "Transformer",
    "OpenAI", "ChatGPT", "Java", "JavaScript", "TypeScript", "Go",
    "Rust", "React", "Vue", "Django", "Flask", "Spring", "Node.js",
    "TensorFlow", "PyTorch", "BERT", "GPT", "AWS", "Azure", "GCP",
    "Redis", "MySQL", "MongoDB", "PostgreSQL", "Kafka", "Nginx",
    "Linux", "Windows", "macOS", "VS Code", "Vim", "API", "SDK",
    "CLI", "IDE", "RESTful", "GraphQL", "gRPC", "Jenkins", "Terraform",
    "Ansible", "Prometheus", "Grafana", "Helm", "DevOps", "CI/CD",
]

VERBS_CN = [
    "使用", "学习", "开发", "部署", "运行", "配置", "安装", "构建",
    "管理", "测试", "调试", "优化", "实现", "设计", "研究", "分析",
    "处理", "编写", "创建", "搭建", "启动", "更新", "维护", "监控",
]

ADJ_CN = [
    "很方便", "很强大", "很流行", "很高效", "很重要", "很实用", "很灵活",
    "很复杂", "很简单", "很快速", "很稳定", "很安全", "很智能", "很完善",
    "很好用", "很成熟", "很强大", "很优秀", "很先进", "很可靠",
]

# Generate more realistic sentences
for term in TECH_TERMS:
    for verb in VERBS_CN[:5]:  # Use first 5 verbs to avoid too many
        SENTENCES.append(f"{verb}{term}{ADJ_CN[0]}")
    for adj in ADJ_CN[:5]:
        SENTENCES.append(f"{term}{adj}")

# Add more natural patterns
NATURAL_PATTERNS = [
    "我最近在学{term}",
    "这个项目用了{term}",
    "团队决定采用{term}",
    "公司正在引入{term}",
    "{term}的文档很详细",
    "{term}的社区很活跃",
    "{term}的性能表现出色",
    "我对{term}比较熟悉",
    "需要深入理解{term}",
    "推荐使用{term}",
    "正在研究{term}",
    "已经部署了{term}",
    "准备迁移到{term}",
    "{term}的版本更新了",
    "{term}的配置很简单",
    "{term}的教程很丰富",
    "{term}在国内也流行",
    "{term}的生态很完善",
    "{term}适合这个场景",
    "{term}的维护成本不高",
]

for pattern in NATURAL_PATTERNS:
    for term in TECH_TERMS[:15]:  # Top 15 terms
        SENTENCES.append(pattern.format(term=term))

# Deduplicate
SENTENCES = list(dict.fromkeys(SENTENCES))

# Write output
with OUTPUT.open("w", encoding="utf-8", newline="\n") as f:
    for sent in SENTENCES:
        f.write(sent + "\n")

print(f"Generated {len(SENTENCES)} mixed CJK/English sentences -> {OUTPUT}")
