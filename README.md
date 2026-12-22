# Horizon para R36H

Minecraft: Java Edition 26.3 rodando **direto no R36H**, sem streaming e sem Wi-Fi, a cerca de 60 fps.

É um port do [Horizon](https://github.com/horizon-rust/horizon), uma reescrita do Minecraft em Rust feita pela comunidade. Aqui ele foi adaptado para a tela, o controle, a GPU Mali-G31 e o 1 GB de RAM do console.

> **O jogo não vem junto.** Você precisa ter o Minecraft: Java Edition. A release traz um conversor que lê a **sua** cópia, no seu computador, e a prepara para o console.

## Do que você precisa

- Um **R36H com dArkOSen** e PortMaster. É a única combinação testada. ArkOS e outros sistemas mais antigos provavelmente não abrem o jogo (ele pede glibc 2.39 ou mais nova).
- Um computador com **Windows ou Linux** (64 bits).
- O **Minecraft: Java Edition 26.3** instalado nele, pelo launcher oficial, PrismLauncher ou PolyMC. Tem que ser a 26.3 exata.
- Cerca de 1,5 GB livres no computador e 1 GB no cartão SD.

## Instalação

**1. Abra o Minecraft 26.3 uma vez** no computador, até o menu, e feche. Isso garante que o launcher baixou todos os arquivos.

**2. Baixe a release.** Na página de [Releases](../../releases), baixe `Horizon-R36H-….zip` e extraia em uma pasta qualquer.

**3. Converta o seu Minecraft.** Na pasta extraída:

- **Windows:** dê dois cliques em `CONVERTER-WINDOWS.bat`. Se o Windows avisar que o arquivo é desconhecido, escolha *Mais informações → Executar assim mesmo*.
- **Linux:** abra um terminal na pasta e rode `./converter-linux.sh`

Ele acha o Minecraft sozinho e termina em poucos minutos com a mensagem **"Pronto!"**.

**4. Copie para o cartão.** Desligue o console, ponha o cartão SD no computador e copie a pasta `ports`, que está dentro de `cartao`, para a partição **EASYROMS**. Ela se junta à pasta `ports` que já existe lá. São milhares de arquivos pequenos, então demora um pouco. Ejete o cartão com segurança.

**5. Jogue.** No console, abra **Ports → Horizon**.

O carregamento leva cerca de 1 minuto. Para sair, aperte **SELECT + START**.

## Configurações

O jogo já vem ajustado para o console: 3 chunks de distância, 55% de resolução e limite de 60 fps. Para mudar, use o menu de vídeo do próprio jogo.

- **4 chunks ou mais:** dá para jogar, mas o fps cai em alguns lugares.
- **Escolheu um preset de gráficos (como o Ultra)?** Na próxima abertura o port volta aos ajustes dele. Para impedir isso, mude `PROTEGER_GRAFICOS=1` para `0` em `ports/Horizon.sh`.
- **Quer menos calor e mais bateria?** Mude `FPS=60` para `FPS=30` no mesmo arquivo.

Seus mundos ficam em `ports/horizon/game`. Faça uma cópia dessa pasta de vez em quando.

## Atualizar para uma versão nova

Copie da release nova só `ports/Horizon.sh` e `ports/horizon/horizon-official`. Mundos, configurações e a conversão continuam valendo, a não ser que as notas da release digam o contrário.

## Problemas comuns

| O que aparece | O que fazer |
|---|---|
| *Não achei o Minecraft 26.3* | Abra a versão 26.3 uma vez no launcher. Se a pasta fica em outro lugar, arraste-a para cima do `.bat`, ou no Linux rode `./converter-linux.sh /caminho/da/pasta`. |
| *Java 25 is needed* | Com o launcher oficial, abra o jogo uma vez: ele baixa o Java certo. Com outro launcher, instale o [Java 25](https://adoptium.net/temurin/releases/?version=25). |
| *Missing … play 26.3 once* | Faltam arquivos do jogo. Abra a 26.3 até o menu e converta de novo. |
| O console diz que faltam os arquivos do jogo | A pasta `ports/horizon/resources` está vazia no cartão. Refaça os passos 3 e 4. |
| Travou no carregamento | Desligue e abra de novo. A abertura seguinte refaz o que pode ter dado problema. |
| Texturas ou cores erradas | Apague `ports/horizon/shaders-compilados.bin`. O jogo cria outro. |

Se não resolver, abra uma [issue](../../issues) com o arquivo `ports/horizon/log.txt`, o modelo do console e a versão do sistema.

## Para quem quer mexer no código

O código é o do Horizon mais as mudanças do port. Como compilar e gerar a release está em [r36h/LEIA-ME.md](r36h/LEIA-ME.md). O README original do projeto está em [README-HORIZON.md](README-HORIZON.md).

## Licença e avisos

O código segue a licença do Horizon, a [GNU LGPL 3.0 ou posterior](LICENSE). As bibliotecas usadas estão em [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Todo o mérito do jogo em si é da [equipe do Horizon](https://github.com/horizon-rust/horizon/graphs/contributors), que não tem ligação com este port nem dá suporte a ele.

**Este não é um produto oficial do Minecraft. Não é aprovado pela Mojang nem pela Microsoft, nem associado a elas.** Este repositório e as releases não contêm arquivos do Minecraft. Não compartilhe a pasta `resources` gerada pelo conversor: ela contém arquivos do jogo.
